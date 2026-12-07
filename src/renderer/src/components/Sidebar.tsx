import { Plus, Settings } from 'lucide-react'
import type { ConnectionStatus, SessionSummary } from '@shared/protocol'
import { SessionList } from './SessionList'
import { StatusIndicator } from './StatusIndicator'

export function Sidebar({
  sessions,
  activeId,
  status,
  disabled,
  onNewChat,
  onSelect,
  onOpenSettings,
}: {
  sessions: SessionSummary[]
  activeId: string | null
  status: ConnectionStatus
  disabled: boolean
  onNewChat: () => void
  onSelect: (id: string) => void
  onOpenSettings: () => void
}): React.JSX.Element {
  return (
    <aside className="sidebar">
      <div className="brand">
        <span className="brand-mark" aria-hidden>
          Y
        </span>
        <div>
          <strong>Hermes</strong>
          <span className="brand-sub">Yggdrasil</span>
        </div>
      </div>

      <button type="button" className="new-chat" onClick={onNewChat} disabled={disabled}>
        <Plus size={16} aria-hidden />
        New chat
      </button>

      <SessionList
        sessions={sessions}
        activeId={activeId}
        disabled={disabled}
        onSelect={onSelect}
      />

      <div className="sidebar-footer">
        <StatusIndicator status={status} compact />
        <button
          type="button"
          className="icon-button"
          onClick={onOpenSettings}
          aria-label="Settings"
          title="Settings"
        >
          <Settings size={18} aria-hidden />
        </button>
      </div>
    </aside>
  )
}
