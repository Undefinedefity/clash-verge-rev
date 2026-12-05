import { ExpandMore } from '@mui/icons-material'
import {
  Accordion,
  AccordionDetails,
  AccordionSummary,
  Alert,
  Box,
  Button,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  FormControl,
  InputLabel,
  MenuItem,
  Select,
  Stack,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableRow,
  ToggleButton,
  ToggleButtonGroup,
  Typography,
} from '@mui/material'
import dayjs from 'dayjs'
import { useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { getTrafficHistory } from '@/services/cmds'
import { useQuery } from '@/services/query-client'
import parseTraffic from '@/utils/parse-traffic'

type TrafficRow = Awaited<ReturnType<typeof getTrafficHistory>>['hours'][number]
type ProcessRow = Awaited<
  ReturnType<typeof getTrafficHistory>
>['processes'][number]
type Totals = { upload: number; download: number }

const addTraffic = (totals: Totals, row: Totals) => {
  totals.upload += row.upload
  totals.download += row.download
}

const formatTraffic = (bytes: number) => parseTraffic(bytes).join(' ')
const dayKey = (timestamp: number) => dayjs(timestamp).format('YYYY-MM-DD')

const sumBy = (rows: TrafficRow[], key: (row: TrafficRow) => string) => {
  const totals = new Map<string, Totals>()
  rows.forEach((row) => {
    const name = key(row)
    const value = totals.get(name) ?? { upload: 0, download: 0 }
    addTraffic(value, row)
    totals.set(name, value)
  })
  return Array.from(totals, ([name, value]) => ({ name, ...value })).sort(
    (a, b) => b.upload + b.download - a.upload - a.download,
  )
}

export const TrafficHistoryDialog = ({ onClose }: { onClose: () => void }) => {
  const { t } = useTranslation()
  const [view, setView] = useState<'daily' | 'hourly'>('daily')
  const [date, setDate] = useState(() => dayjs().format('YYYY-MM-DD'))
  const [selected, setSelected] = useState<number | null>(null)
  const [processFilter, setProcessFilter] = useState<
    'all' | 'proxy' | 'direct' | 'unknown'
  >('proxy')
  const [showAllProcesses, setShowAllProcesses] = useState(false)
  const { data, error, isPending } = useQuery({
    queryKey: ['getTrafficHistory'],
    queryFn: getTrafficHistory,
    refetchInterval: 5_000,
  })

  const dates = useMemo(
    () =>
      Array.from(
        new Set([
          dayjs().format('YYYY-MM-DD'),
          ...(data?.hours ?? []).map((row) => dayKey(row.start)),
          ...(data?.processes ?? []).map((row) => dayKey(row.start)),
          ...(data?.totals ?? []).map((row) => dayKey(row.start)),
          ...(data?.gaps ?? []).map(dayKey),
        ]),
      )
        .sort()
        .reverse(),
    [data],
  )
  const rows = useMemo(
    () =>
      (data?.hours ?? []).filter(
        (row) => view === 'daily' || dayKey(row.start) === date,
      ),
    [data, date, view],
  )
  const periods = useMemo(() => {
    const totals = new Map<
      number,
      Totals & { gap: boolean; hasData: boolean }
    >()
    const periodStart = (start: number) =>
      view === 'daily' ? dayjs(start).startOf('day').valueOf() : start
    const isInView = (start: number) =>
      view === 'daily' || dayKey(start) === date
    ;(data?.totals ?? [])
      .filter((row) => isInView(row.start))
      .forEach((row) => {
        const start = periodStart(row.start)
        const value = totals.get(start) ?? {
          upload: 0,
          download: 0,
          gap: false,
          hasData: false,
        }
        addTraffic(value, row)
        value.hasData = true
        totals.set(start, value)
      })
    ;(data?.gaps ?? []).filter(isInView).forEach((hour) => {
      const start = periodStart(hour)
      const value = totals.get(start) ?? {
        upload: 0,
        download: 0,
        gap: false,
        hasData: false,
      }
      value.gap = true
      totals.set(start, value)
    })
    return Array.from(totals, ([start, value]) => ({ start, ...value })).sort(
      (a, b) => b.start - a.start,
    )
  }, [data, date, view])
  const selectedRows = useMemo(
    () =>
      selected === null
        ? rows
        : rows.filter(
            (row) =>
              (view === 'daily'
                ? dayjs(row.start).startOf('day').valueOf()
                : row.start) === selected,
          ),
    [rows, selected, view],
  )
  const inbound = useMemo(
    () => sumBy(selectedRows, (row) => row.inbound),
    [selectedRows],
  )
  const outbound = useMemo(
    () => sumBy(selectedRows, (row) => row.outbound),
    [selectedRows],
  )
  const nodes = useMemo(
    () =>
      sumBy(
        selectedRows.filter((row) => row.outbound === 'proxy'),
        (row) => row.node,
      ),
    [selectedRows],
  )
  const proxyUsage = outbound.find((item) => item.name === 'proxy')
  const processUsage = useMemo(() => {
    const totals = new Map<string, ProcessRow>()
    ;(data?.processes ?? []).forEach((row) => {
      if (view === 'hourly' && dayKey(row.start) !== date) return
      const start =
        view === 'daily' ? dayjs(row.start).startOf('day').valueOf() : row.start
      if (selected !== null && start !== selected) return
      if (processFilter !== 'all' && row.outbound !== processFilter) return
      const key = JSON.stringify([row.process, row.outbound])
      const value = totals.get(key)
      if (value) addTraffic(value, row)
      else totals.set(key, { ...row })
    })
    return Array.from(totals.values()).sort(
      (a, b) => b.upload + b.download - a.upload - a.download,
    )
  }, [data, date, processFilter, selected, view])
  const inboundName = (name: string) => {
    if (name === 'tun') return t('home.components.traffic.details.tun')
    if (name === 'proxy')
      return t('home.components.traffic.details.proxyInbound')
    if (name === 'other')
      return t('home.components.traffic.details.otherInbound')
    return t('home.components.traffic.details.unknown')
  }
  const outboundName = (name: string) => {
    if (name === 'direct') return t('home.components.traffic.details.direct')
    if (name === 'proxy') return t('home.components.traffic.details.proxy')
    return t('home.components.traffic.details.unknown')
  }

  const breakdown = (
    title: string,
    values: ReturnType<typeof sumBy>,
    label: (name: string) => string,
  ) => (
    <Box sx={{ minWidth: 0, flex: '1 1 220px' }}>
      <Typography variant="subtitle2" gutterBottom>
        {title}
      </Typography>
      {values.map((value) => (
        <Box
          key={value.name}
          sx={{ display: 'flex', flexDirection: 'column', mb: 1 }}
        >
          <Typography variant="body2" sx={{ overflowWrap: 'anywhere' }}>
            {label(value.name)}
          </Typography>
          <Typography variant="caption" color="text.secondary">
            {t('home.components.traffic.details.upload')}:{' '}
            {formatTraffic(value.upload)}
            {' · '}
            {t('home.components.traffic.details.download')}:{' '}
            {formatTraffic(value.download)}
          </Typography>
        </Box>
      ))}
      {values.length === 0 && (
        <Typography variant="body2" color="text.secondary">
          —
        </Typography>
      )}
    </Box>
  )

  return (
    <Dialog open onClose={onClose} maxWidth="md" fullWidth>
      <DialogTitle>{t('home.components.traffic.details.title')}</DialogTitle>
      <DialogContent>
        <Stack spacing={2}>
          <Alert severity="info">
            {t('home.components.traffic.details.limit')}
          </Alert>
          {data && (
            <Typography variant="caption" color="text.secondary">
              {data.started_at > 0 && (
                <>
                  {t('home.components.traffic.details.since', {
                    time: dayjs(data.started_at).format('YYYY-MM-DD HH:mm'),
                  })}
                  {' · '}
                </>
              )}
              {data.collecting
                ? t('home.components.traffic.details.collecting')
                : t('home.components.traffic.details.disconnected')}
            </Typography>
          )}
          <Box
            sx={{
              display: 'flex',
              alignItems: 'center',
              gap: 2,
              flexWrap: 'wrap',
            }}
          >
            <ToggleButtonGroup
              size="small"
              exclusive
              value={view}
              onChange={(_, next: 'daily' | 'hourly' | null) => {
                if (next) {
                  setView(next)
                  setSelected(null)
                }
              }}
            >
              <ToggleButton value="daily">
                {t('home.components.traffic.details.daily')}
              </ToggleButton>
              <ToggleButton value="hourly">
                {t('home.components.traffic.details.hourly')}
              </ToggleButton>
            </ToggleButtonGroup>
            {view === 'hourly' && (
              <FormControl size="small" sx={{ minWidth: 160 }}>
                <InputLabel id="traffic-history-date">
                  {t('home.components.traffic.details.date')}
                </InputLabel>
                <Select
                  labelId="traffic-history-date"
                  label={t('home.components.traffic.details.date')}
                  value={date}
                  onChange={(event) => {
                    setDate(event.target.value)
                    setSelected(null)
                  }}
                >
                  {dates.map((day) => (
                    <MenuItem key={day} value={day}>
                      {day}
                    </MenuItem>
                  ))}
                </Select>
              </FormControl>
            )}
          </Box>
          {isPending && (
            <Typography>
              {t('home.components.traffic.details.loading')}
            </Typography>
          )}
          {error && (
            <Alert severity="error">
              {t('home.components.traffic.details.error')}
            </Alert>
          )}
          {data && (
            <>
              <Box sx={{ display: 'flex', alignItems: 'center', gap: 2 }}>
                <Typography variant="subtitle1">
                  {t('home.components.traffic.details.selectedPeriod')}
                  {selected !== null &&
                    `: ${dayjs(selected).format(view === 'daily' ? 'YYYY-MM-DD' : 'YYYY-MM-DD HH:mm Z')}`}
                </Typography>
                {selected !== null && (
                  <Button size="small" onClick={() => setSelected(null)}>
                    {t('home.components.traffic.details.clearSelection')}
                  </Button>
                )}
              </Box>
              <Box sx={{ p: 1.5, borderRadius: 2, bgcolor: 'action.hover' }}>
                <Typography variant="subtitle2">
                  {t('home.components.traffic.details.vpnEstimate')}
                </Typography>
                <Typography variant="h6">
                  {proxyUsage
                    ? formatTraffic(proxyUsage.upload + proxyUsage.download)
                    : '—'}
                </Typography>
                {proxyUsage && (
                  <Typography variant="body2">
                    {t('home.components.traffic.details.upload')}:{' '}
                    {formatTraffic(proxyUsage.upload)}
                    {' · '}
                    {t('home.components.traffic.details.download')}:{' '}
                    {formatTraffic(proxyUsage.download)}
                  </Typography>
                )}
                {!proxyUsage && (
                  <Typography variant="body2">
                    {t('home.components.traffic.details.vpnNoData')}
                  </Typography>
                )}
                <Typography variant="caption" color="text.secondary">
                  {t('home.components.traffic.details.vpnEstimateHint')}
                </Typography>
              </Box>
              <Box sx={{ display: 'flex', flexWrap: 'wrap', gap: 3 }}>
                {breakdown(
                  t('home.components.traffic.details.inbound'),
                  inbound,
                  inboundName,
                )}
                {breakdown(
                  t('home.components.traffic.details.outbound'),
                  outbound,
                  outboundName,
                )}
                {breakdown(
                  t('home.components.traffic.details.nodeBreakdown'),
                  nodes,
                  (name) =>
                    name || t('home.components.traffic.details.unknown'),
                )}
              </Box>
              <Accordion
                disableGutters
                elevation={0}
                sx={{ border: 1, borderColor: 'divider' }}
              >
                <AccordionSummary expandIcon={<ExpandMore />}>
                  <Typography variant="subtitle1">
                    {t('home.components.traffic.details.processTitle')}
                  </Typography>
                </AccordionSummary>
                <AccordionDetails>
                  <Typography
                    variant="caption"
                    color="text.secondary"
                    sx={{ display: 'block' }}
                  >
                    {data.process_started_at > 0
                      ? t('home.components.traffic.details.processSince', {
                          time: dayjs(data.process_started_at).format(
                            'YYYY-MM-DD HH:mm',
                          ),
                        })
                      : t('home.components.traffic.details.processNotStarted')}
                  </Typography>
                  <Typography
                    variant="caption"
                    color="text.secondary"
                    sx={{ display: 'block' }}
                  >
                    {t('home.components.traffic.details.processHint')}
                  </Typography>
                  <ToggleButtonGroup
                    size="small"
                    exclusive
                    value={processFilter}
                    sx={{ my: 1, flexWrap: 'wrap' }}
                    onChange={(_, next: typeof processFilter | null) => {
                      if (next) setProcessFilter(next)
                    }}
                  >
                    <ToggleButton value="proxy">
                      {t('home.components.traffic.details.proxy')}
                    </ToggleButton>
                    <ToggleButton value="direct">
                      {t('home.components.traffic.details.direct')}
                    </ToggleButton>
                    <ToggleButton value="unknown">
                      {t('home.components.traffic.details.unknown')}
                    </ToggleButton>
                    <ToggleButton value="all">
                      {t('home.components.traffic.details.processAll')}
                    </ToggleButton>
                  </ToggleButtonGroup>
                  {processUsage.length === 0 ? (
                    <Typography variant="body2" color="text.secondary">
                      {t('home.components.traffic.details.processNoData')}
                    </Typography>
                  ) : (
                    <Box sx={{ overflowX: 'auto' }}>
                      <Table size="small">
                        <TableHead>
                          <TableRow>
                            <TableCell>
                              {t('home.components.traffic.details.processName')}
                            </TableCell>
                            <TableCell>
                              {t('home.components.traffic.details.outbound')}
                            </TableCell>
                            <TableCell align="right">
                              {t('home.components.traffic.details.upload')}
                            </TableCell>
                            <TableCell align="right">
                              {t('home.components.traffic.details.download')}
                            </TableCell>
                            <TableCell align="right">
                              {t('home.components.traffic.details.total')}
                            </TableCell>
                          </TableRow>
                        </TableHead>
                        <TableBody>
                          {(showAllProcesses
                            ? processUsage
                            : processUsage.slice(0, 20)
                          ).map((item) => (
                            <TableRow
                              key={JSON.stringify([
                                item.process,
                                item.outbound,
                              ])}
                            >
                              <TableCell sx={{ overflowWrap: 'anywhere' }}>
                                {item.process ||
                                  t('home.components.traffic.details.unknown')}
                              </TableCell>
                              <TableCell>
                                {outboundName(item.outbound)}
                              </TableCell>
                              <TableCell align="right">
                                {formatTraffic(item.upload)}
                              </TableCell>
                              <TableCell align="right">
                                {formatTraffic(item.download)}
                              </TableCell>
                              <TableCell align="right">
                                {formatTraffic(item.upload + item.download)}
                              </TableCell>
                            </TableRow>
                          ))}
                        </TableBody>
                      </Table>
                      {processUsage.length > 20 && (
                        <Button
                          size="small"
                          onClick={() => setShowAllProcesses(!showAllProcesses)}
                        >
                          {showAllProcesses
                            ? t(
                                'home.components.traffic.details.showFewerProcesses',
                              )
                            : t(
                                'home.components.traffic.details.showAllProcesses',
                              )}
                        </Button>
                      )}
                    </Box>
                  )}
                </AccordionDetails>
              </Accordion>
              {periods.length === 0 ? (
                <Typography color="text.secondary">
                  {t('home.components.traffic.details.empty')}
                </Typography>
              ) : (
                <Box sx={{ overflowX: 'auto' }}>
                  <Typography variant="caption" color="text.secondary">
                    {t('home.components.traffic.details.selectHint')}{' '}
                    {t('home.components.traffic.details.gapHint')}
                  </Typography>
                  <Table size="small">
                    <TableHead>
                      <TableRow>
                        <TableCell>
                          {t('home.components.traffic.details.period')}
                        </TableCell>
                        <TableCell align="right">
                          {t('home.components.traffic.details.upload')}
                        </TableCell>
                        <TableCell align="right">
                          {t('home.components.traffic.details.download')}
                        </TableCell>
                        <TableCell align="right">
                          {t('home.components.traffic.details.total')}
                        </TableCell>
                      </TableRow>
                    </TableHead>
                    <TableBody>
                      {periods.map((period) => (
                        <TableRow
                          key={period.start}
                          hover
                          selected={selected === period.start}
                        >
                          <TableCell>
                            <Button
                              size="small"
                              onClick={() => setSelected(period.start)}
                            >
                              {dayjs(period.start).format(
                                view === 'daily'
                                  ? 'YYYY-MM-DD'
                                  : 'YYYY-MM-DD HH:mm Z',
                              )}
                            </Button>
                            {period.gap && (
                              <Typography
                                component="span"
                                variant="caption"
                                color="warning.main"
                              >
                                {' '}
                                {t('home.components.traffic.details.gap')}
                              </Typography>
                            )}
                          </TableCell>
                          <TableCell align="right">
                            {period.hasData
                              ? formatTraffic(period.upload)
                              : '—'}
                          </TableCell>
                          <TableCell align="right">
                            {period.hasData
                              ? formatTraffic(period.download)
                              : '—'}
                          </TableCell>
                          <TableCell align="right">
                            {period.hasData
                              ? formatTraffic(period.upload + period.download)
                              : '—'}
                          </TableCell>
                        </TableRow>
                      ))}
                    </TableBody>
                  </Table>
                </Box>
              )}
            </>
          )}
        </Stack>
      </DialogContent>
      <DialogActions>
        <Button onClick={onClose}>
          {t('home.components.traffic.details.close')}
        </Button>
      </DialogActions>
    </Dialog>
  )
}
