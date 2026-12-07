import type { SessionSnapshot, StoredMessage } from '@shared/protocol'
import { Composer } from './Composer'
import { Transcript } from './Transcript'
import { StatusIndicator } from './StatusIndicator'
import type { ConnectionStatus } from '@shared/protocol'

export function SessionWorkspace({
  snapshot,
  messages,
  status,
  hasTicket,
  inFlight,
  loading,
  currentModel,
  onOpenModels,
  onSend,
}: {
  snapshot: SessionSnapshot | null
  messages: StoredMessage[]
  status: ConnectionStatus
  hasTicket: boolean
  inFlight: boolean
  loading: boolean
  currentModel: string
  onOpenModels: () => void
  onSend: (text: string) => void
}): React.JSX.Element {
  return (
    <div className="workspace">
      <header className="workspace-header">
        <div>
          <h1>{snapshot?.session.title ?? 'Hermes'}</h1>
          <p className="workspace-subtitle">Yggdrasil channel</p>
        </div>
        <div className="workspace-actions">
          <button type="button" className="model-button" onClick={onOpenModels}>
            {currentModel || 'Select model'}
          </button>
          <StatusIndicator status={status} />
        </div>
      </header>
      <Transcript messages={messages} loading={loading} />
      <Composer status={status} hasTicket={hasTicket} inFlight={inFlight} onSend={onSend} />
    </div>
  )
}
