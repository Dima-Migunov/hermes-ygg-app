import { ArrowLeft } from 'lucide-react'
import type { ClientConfig, ConnectionStatus, Identity } from '@shared/protocol'
import { SettingsPanel } from './SettingsPanel'

export function SettingsPage({
  identity,
  config,
  status,
  onBack,
  onSaveTicket,
  onConnect,
  onDisconnect,
}: {
  identity: Identity | null
  config: ClientConfig
  status: ConnectionStatus
  onBack: () => void
  onSaveTicket: (ticket: string) => Promise<string | null>
  onConnect: () => void
  onDisconnect: () => void
}): React.JSX.Element {
  return (
    <div className="workspace settings-page">
      <header className="workspace-header">
        <button type="button" className="back-button" onClick={onBack} aria-label="Back to chat">
          <ArrowLeft size={16} aria-hidden />
          Back
        </button>
        <div>
          <h1>Settings</h1>
          <p className="workspace-subtitle">Connection, identity, and server ticket</p>
        </div>
      </header>
      <SettingsPanel
        identity={identity}
        config={config}
        status={status}
        onSaveTicket={onSaveTicket}
        onConnect={onConnect}
        onDisconnect={onDisconnect}
      />
    </div>
  )
}
