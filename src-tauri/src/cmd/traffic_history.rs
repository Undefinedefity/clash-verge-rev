use super::{CmdResult, StringifyErr as _};
use crate::core::traffic_history::{self, TrafficHistory};

#[tauri::command]
#[specta::specta]
pub fn get_traffic_history() -> CmdResult<TrafficHistory> {
    traffic_history::snapshot().stringify_err()
}
