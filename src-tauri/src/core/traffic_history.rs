use std::{collections::HashMap, sync::OnceLock, time::Duration};

use chrono::{Local, Offset as _};
use serde::{Deserialize, Serialize};
use tauri_plugin_mihomo::models::{Connections, ProxyType};

use crate::{
    Type,
    core::handle,
    logging,
    process::AsyncHandler,
    utils::{dirs, help},
};

const HOUR: i64 = 3_600_000;
const RETENTION: i64 = 7 * 24 * HOUR;
const MAX_ROWS_PER_HOUR: usize = 128;
const MAX_SAMPLE_GAP: i64 = 5_000;
static HISTORY: OnceLock<parking_lot::RwLock<State>> = OnceLock::new();
static SAVE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct TrafficRow {
    pub start: i64,
    pub inbound: String,
    pub outbound: String,
    pub node: String,
    pub upload: u64,
    pub download: u64,
}

#[derive(Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct TrafficTotal {
    pub start: i64,
    pub upload: u64,
    pub download: u64,
}

#[derive(Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct ProcessTrafficRow {
    pub start: i64,
    pub process: String,
    pub outbound: String,
    pub upload: u64,
    pub download: u64,
}

#[derive(Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct TrafficHistory {
    pub started_at: i64,
    pub collecting: bool,
    pub hours: Vec<TrafficRow>,
    pub totals: Vec<TrafficTotal>,
    pub gaps: Vec<i64>,
    #[serde(default)]
    pub last_seen: i64,
    #[serde(default)]
    pub process_started_at: i64,
    #[serde(default)]
    pub processes: Vec<ProcessTrafficRow>,
}

#[derive(Default)]
struct State {
    history: TrafficHistory,
    error: Option<String>,
    ready: bool,
}

fn state() -> &'static parking_lot::RwLock<State> {
    HISTORY.get_or_init(|| parking_lot::RwLock::new(State::default()))
}

pub fn snapshot() -> Result<TrafficHistory, String> {
    let mut history = {
        let state = state().read();
        if let Some(error) = &state.error {
            return Err(error.clone());
        }
        state.history.clone()
    };
    let now = Local::now().timestamp_millis();
    if !history.collecting && history.last_seen > 0 {
        let last_seen = history.last_seen;
        mark_gap(&mut history, last_seen, now);
    }
    prune(&mut history, now);
    Ok(history)
}

fn hour(timestamp: i64) -> i64 {
    use chrono::TimeZone as _;
    let offset = Local
        .timestamp_millis_opt(timestamp)
        .single()
        .map_or(0, |time| i64::from(time.offset().fix().local_minus_utc()) * 1_000);
    (timestamp + offset).div_euclid(HOUR) * HOUR - offset
}

fn mark_gap(history: &mut TrafficHistory, from: i64, to: i64) {
    let mut time = from.max(to - RETENTION);
    while time <= to {
        let start = hour(time);
        if !history.gaps.contains(&start) {
            history.gaps.push(start);
        }
        time += HOUR;
    }
    let last = hour(to);
    if !history.gaps.contains(&last) {
        history.gaps.push(last);
    }
}

fn prune(history: &mut TrafficHistory, now: i64) {
    let cutoff = hour(now - RETENTION);
    history.hours.retain(|row| row.start >= cutoff);
    history.totals.retain(|row| row.start >= cutoff);
    history.gaps.retain(|start| *start >= cutoff);
    history.processes.retain(|row| row.start >= cutoff);
}

fn process_name<'a>(name: &'a str, path: &'a str) -> &'a str {
    let value = if name.trim().is_empty() { path } else { name };
    value.rsplit(['/', '\\']).next().unwrap_or("").trim()
}

fn inbound(value: &str) -> &'static str {
    match value {
        "Tun" => "tun",
        "HTTP" | "HTTPS" | "Socks4" | "Socks5" => "proxy",
        "" => "unknown",
        _ => "other",
    }
}

fn outbound(node: &str, types: &HashMap<String, Option<ProxyType>>) -> &'static str {
    match types.get(node).and_then(Option::as_ref) {
        Some(ProxyType::Direct) => "direct",
        Some(
            ProxyType::Shadowsocks
            | ProxyType::ShadowsocksR
            | ProxyType::Snell
            | ProxyType::Socks5
            | ProxyType::Http
            | ProxyType::Vmess
            | ProxyType::Vless
            | ProxyType::Trojan
            | ProxyType::Hysteria
            | ProxyType::Hysteria2
            | ProxyType::WireGuard
            | ProxyType::Tuic
            | ProxyType::Ssh
            | ProxyType::Mieru
            | ProxyType::Masque
            | ProxyType::AnyTLS
            | ProxyType::Sudoku
            | ProxyType::TrustTunnel
            | ProxyType::OpenVPN
            | ProxyType::Tailscale
            | ProxyType::GostRelay,
        ) => "proxy",
        None if node == "DIRECT" && !types.contains_key(node) => "direct",
        _ => "unknown",
    }
}

fn add_row(
    history: &mut TrafficHistory,
    start: i64,
    inbound: &str,
    outbound: &str,
    node: &str,
    upload: u64,
    download: u64,
) {
    if upload == 0 && download == 0 {
        return;
    }
    let node: String = node.chars().take(128).collect();
    let mut inbound = inbound;
    let mut node = node.as_str();
    if !history
        .hours
        .iter()
        .any(|r| r.start == start && r.inbound == inbound && r.outbound == outbound && r.node == node)
        && history.hours.iter().filter(|r| r.start == start).count() >= MAX_ROWS_PER_HOUR
    {
        inbound = "unknown";
        node = "";
    }
    if let Some(row) = history
        .hours
        .iter_mut()
        .find(|r| r.start == start && r.inbound == inbound && r.outbound == outbound && r.node == node)
    {
        row.upload = row.upload.saturating_add(upload);
        row.download = row.download.saturating_add(download);
    } else {
        history.hours.push(TrafficRow {
            start,
            inbound: inbound.into(),
            outbound: outbound.into(),
            node: node.into(),
            upload,
            download,
        });
    }
}

fn add_process_row(
    history: &mut TrafficHistory,
    start: i64,
    process: &str,
    outbound: &str,
    upload: u64,
    download: u64,
) {
    if upload == 0 && download == 0 {
        return;
    }
    let name: String = process.chars().take(128).collect();
    let mut process = name.as_str();
    if !history
        .processes
        .iter()
        .any(|row| row.start == start && row.process == process && row.outbound == outbound)
        && history.processes.iter().filter(|row| row.start == start).count() >= MAX_ROWS_PER_HOUR
    {
        process = "";
    }
    if let Some(row) = history
        .processes
        .iter_mut()
        .find(|row| row.start == start && row.process == process && row.outbound == outbound)
    {
        row.upload = row.upload.saturating_add(upload);
        row.download = row.download.saturating_add(download);
    } else {
        history.processes.push(ProcessTrafficRow {
            start,
            process: process.into(),
            outbound: outbound.into(),
            upload,
            download,
        });
    }
}

struct Baseline {
    time: i64,
    upload: u64,
    download: u64,
    connections: HashMap<String, (u64, u64)>,
}

fn observe(
    history: &mut TrafficHistory,
    baseline: &mut Option<Baseline>,
    snapshot: Connections,
    types: &HashMap<String, Option<ProxyType>>,
    now: i64,
) {
    let start = hour(now);
    let old = baseline.take();
    let valid = old.as_ref().is_some_and(|old| {
        now >= old.time
            && now - old.time <= MAX_SAMPLE_GAP
            && snapshot.upload_total >= old.upload
            && snapshot.download_total >= old.download
    });
    if let Some(old) = &old {
        if !valid {
            mark_gap(history, old.time, now);
        }
    } else {
        let last_seen = if history.last_seen == 0 {
            now
        } else {
            history.last_seen.max(now - RETENTION)
        };
        mark_gap(history, last_seen, now);
    }
    if history.started_at == 0 {
        history.started_at = now;
    }
    if history.process_started_at == 0 {
        history.process_started_at = now;
    }
    if valid && let Some(old) = &old {
        let upload = snapshot.upload_total - old.upload;
        let download = snapshot.download_total - old.download;
        if let Some(total) = history.totals.iter_mut().find(|r| r.start == start) {
            total.upload = total.upload.saturating_add(upload);
            total.download = total.download.saturating_add(download);
        } else {
            history.totals.push(TrafficTotal {
                start,
                upload,
                download,
            });
        }
        let mut classified: HashMap<(&str, &str, &str), (u64, u64)> = HashMap::new();
        let mut processes: HashMap<(&str, &str), (u64, u64)> = HashMap::new();
        for connection in snapshot.connections.as_deref().unwrap_or_default() {
            let prior = old.connections.get(&connection.id).copied().or_else(|| {
                chrono::DateTime::parse_from_rfc3339(&connection.start)
                    .ok()
                    .filter(|started| started.timestamp_millis() >= old.time)
                    .map(|_| (0, 0))
            });
            if let Some((upload, download)) = prior {
                let node = connection.chains.first().map_or("", String::as_str);
                let entry = classified
                    .entry((
                        inbound(connection.metadata.connection_type.as_str()),
                        outbound(node, types),
                        node,
                    ))
                    .or_default();
                entry.0 = entry.0.saturating_add(connection.upload.saturating_sub(upload));
                entry.1 = entry.1.saturating_add(connection.download.saturating_sub(download));
                let process = process_name(&connection.metadata.process, &connection.metadata.process_path);
                let entry = processes.entry((process, outbound(node, types))).or_default();
                entry.0 = entry.0.saturating_add(connection.upload.saturating_sub(upload));
                entry.1 = entry.1.saturating_add(connection.download.saturating_sub(download));
            }
        }
        for ((inbound, outbound, node), (upload, download)) in classified {
            add_row(history, start, inbound, outbound, node, upload, download);
        }
        for ((process, outbound), (upload, download)) in processes {
            add_process_row(history, start, process, outbound, upload, download);
        }
    }
    let connections = snapshot
        .connections
        .unwrap_or_default()
        .into_iter()
        .map(|c| (c.id, (c.upload, c.download)))
        .collect();
    *baseline = Some(Baseline {
        time: now,
        upload: snapshot.upload_total,
        download: snapshot.download_total,
        connections,
    });
    history.collecting = true;
    history.last_seen = now;
    prune(history, now);
}

pub async fn flush() {
    let _save = SAVE_LOCK.lock().await;
    let history = {
        let mut state = state().write();
        if !state.ready {
            return;
        }
        prune(&mut state.history, Local::now().timestamp_millis());
        state.history.clone()
    };
    let result = match dirs::app_home_dir() {
        Ok(dir) => help::save_yaml(&dir.join("traffic-history.yaml"), &history, None).await,
        Err(error) => Err(error),
    };
    match result {
        Ok(()) => state().write().error = None,
        Err(error) => {
            logging!(warn, Type::File, "Failed to save traffic history: {error:#}");
            state().write().error = Some(format!("Failed to save traffic history: {error:#}"));
        }
    }
}

pub fn start() {
    let path = match dirs::app_home_dir() {
        Ok(dir) => dir.join("traffic-history.yaml"),
        Err(error) => {
            state().write().error = Some(error.to_string());
            return;
        }
    };
    match std::fs::read_to_string(&path) {
        Ok(content) => match serde_yaml_ng::from_str::<TrafficHistory>(&content) {
            Ok(mut history) => {
                history.collecting = false;
                state().write().history = history;
            }
            Err(error) => {
                state().write().error = Some(format!("Failed to read traffic history: {error}"));
                return;
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            state().write().error = Some(format!("Failed to read traffic history: {error}"));
            return;
        }
    }
    state().write().ready = true;
    AsyncHandler::spawn(move || async move {
        let mut baseline = None;
        let mut types = HashMap::new();
        let mut refresh_types = tokio::time::Instant::now() - Duration::from_secs(30);
        let mut save_at = tokio::time::Instant::now();
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            if handle::Handle::global().is_exiting() {
                state().write().history.collecting = false;
                baseline = None;
                continue;
            }
            let mihomo = handle::Handle::mihomo();
            if refresh_types.elapsed() >= Duration::from_secs(30) {
                let requests = async { tokio::join!(mihomo.get_proxies(), mihomo.get_proxy_providers()) };
                if let Ok((Ok(proxies), Ok(providers))) = tokio::time::timeout(Duration::from_secs(2), requests).await {
                    let mut next = HashMap::new();
                    for (name, proxy) in proxies.proxies {
                        next.insert(name, Some(proxy.proxy_type));
                    }
                    for provider in providers.providers.into_values() {
                        for proxy in provider.proxies {
                            match next.entry(proxy.name) {
                                std::collections::hash_map::Entry::Vacant(entry) => {
                                    entry.insert(Some(proxy.proxy_type));
                                }
                                std::collections::hash_map::Entry::Occupied(mut entry) => {
                                    if entry.get().as_ref() != Some(&proxy.proxy_type) {
                                        entry.insert(None);
                                    }
                                }
                            }
                        }
                    }
                    types = next;
                } else {
                    types.clear();
                }
                refresh_types = tokio::time::Instant::now();
            }
            match tokio::time::timeout(Duration::from_secs(3), mihomo.get_connections()).await {
                Ok(Ok(connections)) => {
                    let now = Local::now().timestamp_millis();
                    let mut state = state().write();
                    if !handle::Handle::global().is_exiting() {
                        observe(&mut state.history, &mut baseline, connections, &types, now);
                    }
                }
                _ => {
                    state().write().history.collecting = false;
                    baseline = None;
                }
            }
            if save_at.elapsed() >= Duration::from_secs(10) {
                flush().await;
                save_at = tokio::time::Instant::now();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(total: u64, connection: Option<(&str, u64)>) -> serde_json::Result<Connections> {
        let connections = connection
            .map(|(id, bytes)| {
                serde_json::json!({
                    "id": id,
                    "metadata": {"type": "Tun"},
                    "upload": bytes,
                    "download": bytes,
                    "start": "2026-12-05T00:00:00Z",
                    "chains": ["DIRECT"]
                })
            })
            .into_iter()
            .collect::<Vec<_>>();
        serde_json::from_value(serde_json::json!({
            "uploadTotal": total,
            "downloadTotal": total,
            "connections": connections
        }))
    }

    #[test]
    fn existing_connections_are_baselined_and_short_connections_remain_in_total() -> serde_json::Result<()> {
        let mut history = TrafficHistory::default();
        let mut baseline = None;
        let types = HashMap::new();
        let now = 1_798_000_000_000;
        observe(&mut history, &mut baseline, sample(100, Some(("a", 80)))?, &types, now);
        observe(
            &mut history,
            &mut baseline,
            sample(150, Some(("a", 100)))?,
            &types,
            now + 1_000,
        );
        assert_eq!(history.totals[0].upload, 50);
        assert_eq!(history.hours[0].upload, 20);
        assert_eq!(history.hours[0].inbound, "tun");
        assert_eq!(history.hours[0].outbound, "direct");
        Ok(())
    }

    #[test]
    fn reset_and_outage_start_a_new_baseline() -> serde_json::Result<()> {
        let mut history = TrafficHistory::default();
        let mut baseline = None;
        let types = HashMap::new();
        let now = 1_798_000_000_000;
        observe(&mut history, &mut baseline, sample(100, Some(("a", 80)))?, &types, now);
        observe(
            &mut history,
            &mut baseline,
            sample(10, Some(("a", 90)))?,
            &types,
            now + 1_000,
        );
        observe(
            &mut history,
            &mut baseline,
            sample(20, Some(("a", 100)))?,
            &types,
            now + 2_000,
        );
        assert_eq!(history.totals[0].upload, 10);
        assert_eq!(history.hours[0].upload, 10);
        assert!(history.gaps.contains(&hour(now + 1_000)));
        observe(
            &mut history,
            &mut baseline,
            sample(200, Some(("a", 190)))?,
            &types,
            now + 20_000,
        );
        assert_eq!(history.totals[0].upload, 10);
        assert_eq!(history.hours[0].upload, 10);
        Ok(())
    }

    #[test]
    fn old_history_is_preserved_and_process_recording_starts_from_new_baseline() -> anyhow::Result<()> {
        let now = 1_798_000_000_000;
        let old_start = now - HOUR;
        let old_yaml = format!(
            "started_at: 1\ncollecting: false\nhours: []\ntotals:\n  - {{ start: {old_start}, upload: 123, download: 456 }}\ngaps: []\nlast_seen: {old_start}\n"
        );
        let mut history: TrafficHistory = serde_yaml_ng::from_str(&old_yaml)?;
        assert_eq!(history.process_started_at, 0);
        assert!(history.processes.is_empty());

        let mut baseline = None;
        let types = HashMap::new();
        let mut first = sample(100, Some(("a", 80)))?;
        if let Some(connection) = first.connections.as_mut().and_then(|items| items.first_mut()) {
            connection.metadata.process_path = r"C:\Users\person\Browser.exe".into();
        }
        let mut second = sample(150, Some(("a", 100)))?;
        if let Some(connection) = second.connections.as_mut().and_then(|items| items.first_mut()) {
            connection.metadata.process_path = r"C:\Users\person\Browser.exe".into();
        }
        observe(&mut history, &mut baseline, first, &types, now);
        assert!(history.processes.is_empty());
        observe(&mut history, &mut baseline, second, &types, now + 1_000);
        assert_eq!(history.process_started_at, now);
        assert_eq!(history.processes.len(), 1);
        assert_eq!(history.processes[0].process, "Browser.exe");
        assert_eq!(history.processes[0].outbound, "direct");
        assert_eq!(history.processes[0].upload, 20);
        assert!(
            history
                .totals
                .iter()
                .any(|row| row.start == old_start && row.upload == 123)
        );
        Ok(())
    }

    #[test]
    fn process_rows_are_bounded_and_overflow_preserves_egress() {
        let mut history = TrafficHistory::default();
        for index in 0..=MAX_ROWS_PER_HOUR {
            add_process_row(&mut history, 0, &format!("app-{index}"), "proxy", 1, 2);
        }
        add_process_row(&mut history, 0, "another-app", "direct", 1, 2);
        assert_eq!(history.processes.len(), MAX_ROWS_PER_HOUR + 2);
        assert!(
            history
                .processes
                .iter()
                .any(|row| row.process.is_empty() && row.outbound == "proxy")
        );
        assert!(
            history
                .processes
                .iter()
                .any(|row| row.process.is_empty() && row.outbound == "direct")
        );
        assert_eq!(
            history.processes.iter().map(|row| row.upload).sum::<u64>(),
            (MAX_ROWS_PER_HOUR + 2) as u64
        );
    }

    #[test]
    fn route_overflow_preserves_egress_classification() {
        let mut history = TrafficHistory::default();
        for index in 0..=MAX_ROWS_PER_HOUR {
            add_row(&mut history, 0, "tun", "proxy", &format!("node-{index}"), 1, 2);
        }
        add_row(&mut history, 0, "proxy", "direct", "DIRECT", 1, 2);
        assert_eq!(history.hours.len(), MAX_ROWS_PER_HOUR + 2);
        assert!(
            history
                .hours
                .iter()
                .any(|row| row.inbound == "unknown" && row.node.is_empty() && row.outbound == "proxy")
        );
        assert!(
            history
                .hours
                .iter()
                .any(|row| row.inbound == "unknown" && row.node.is_empty() && row.outbound == "direct")
        );
        assert_eq!(
            history.hours.iter().map(|row| row.upload).sum::<u64>(),
            (MAX_ROWS_PER_HOUR + 2) as u64
        );
    }
}
