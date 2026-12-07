import type { StoredMessage } from '@shared/protocol'
import { Markdown } from './Markdown'

export function MessageItem({ message }: { message: StoredMessage }): React.JSX.Element {
  const isAssistant = message.role === 'assistant'
  return (
    <article className={`message message-${message.role}`}>
      <header className="message-header">
        <span>{isAssistant ? 'Hermes' : 'You'}</span>
        {message.status === 'streaming' && <span className="message-streaming">streaming…</span>}
        {message.status === 'failed' && <span className="message-failed">failed</span>}
        {message.status === 'interrupted' && <span className="message-failed">interrupted</span>}
      </header>
      <div className="message-body">
        {isAssistant ? (
          message.content ? (
            <Markdown content={message.content} />
          ) : (
            <span className="message-placeholder">Waiting for the agent…</span>
          )
        ) : (
          <p className="message-text">{message.content}</p>
        )}
      </div>
      {message.error && (
        <p className="message-error" role="alert">
          {message.error.message}
        </p>
      )}
    </article>
  )
}
