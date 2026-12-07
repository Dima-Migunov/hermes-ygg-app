import type { StoredMessage } from '@shared/protocol'
import { MessageItem } from './MessageItem'

export function Transcript({
  messages,
  loading,
}: {
  messages: StoredMessage[]
  loading: boolean
}): React.JSX.Element {
  return (
    <section className="transcript" aria-label="Conversation">
      {loading && <p className="transcript-empty">Loading conversation…</p>}
      {!loading && messages.length === 0 && (
        <div className="transcript-empty">
          <h2>Start a conversation</h2>
          <p>Send a prompt to reach the Hermes agent over Yggdrasil.</p>
        </div>
      )}
      {messages.map((message) => (
        <MessageItem key={message.id} message={message} />
      ))}
      <span id="transcript-end" />
    </section>
  )
}
