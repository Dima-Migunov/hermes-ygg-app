import type { ConnectionStatus } from '@shared/protocol'

const LABELS: Record<ConnectionStatus['state'], string> = {
  disconnected: 'Disconnected',
  connecting: 'Connecting',
  connected: 'Connected',
  error: 'Connection error',
}

export function StatusIndicator({
  status,
  compact = false,
}: {
  status: ConnectionStatus
  compact?: boolean
}): React.JSX.Element {
  return (
    <span
      className={`status status-${status.state}${compact ? ' status-compact' : ''}`}
      role="status"
      title={status.message ?? LABELS[status.state]}
    >
      <span className="status-dot" aria-hidden />
      <span className="status-label">{LABELS[status.state]}</span>
    </span>
  )
}
