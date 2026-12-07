import type { SessionSummary } from '@shared/protocol'

export function SessionList({
  sessions,
  activeId,
  disabled,
  onSelect,
}: {
  sessions: SessionSummary[]
  activeId: string | null
  disabled: boolean
  onSelect: (id: string) => void
}): React.JSX.Element {
  if (sessions.length === 0) {
    return <p className="session-empty">No chats yet.</p>
  }

  return (
    <nav className="session-list" aria-label="Chats">
      {sessions.map((session) => (
        <button
          key={session.id}
          type="button"
          className={`session-row${session.id === activeId ? ' session-row-active' : ''}`}
          onClick={() => onSelect(session.id)}
          disabled={disabled}
          aria-current={session.id === activeId ? 'page' : undefined}
          title={session.title}
        >
          <span className="session-title">{session.title}</span>
          <span className="session-time">
            {new Date(session.updatedAt).toLocaleDateString(undefined, {
              month: 'short',
              day: 'numeric',
            })}
          </span>
        </button>
      ))}
    </nav>
  )
}
