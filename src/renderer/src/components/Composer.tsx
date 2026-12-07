import { useEffect, useRef, useState } from 'react'
import { ArrowUp } from 'lucide-react'
import type { ConnectionStatus } from '@shared/protocol'

export function Composer({
  status,
  hasTicket,
  inFlight,
  onSend,
}: {
  status: ConnectionStatus
  hasTicket: boolean
  inFlight: boolean
  onSend: (text: string) => void
}): React.JSX.Element {
  const [text, setText] = useState('')
  const disabled = status.state !== 'connected' || !hasTicket || inFlight
  const hint = !hasTicket
    ? 'Save a server ticket in Settings to connect.'
    : status.state !== 'connected'
      ? 'Waiting for the Yggdrasil connection.'
      : inFlight
        ? 'Hermes is responding…'
        : null
  const textarea = useRef<HTMLTextAreaElement>(null)

  useEffect(() => {
    const element = textarea.current
    if (!element) return
    element.style.height = 'auto'
    element.style.height = `${Math.min(element.scrollHeight, 220)}px`
  }, [text])

  function submit(): void {
    if (disabled || !text.trim()) return
    onSend(text)
    setText('')
  }

  return (
    <div className="composer">
      {hint && <p className="composer-hint">{hint}</p>}
      <div className="composer-row">
        <textarea
          ref={textarea}
          rows={1}
          value={text}
          placeholder={disabled ? 'Composer unavailable' : 'Message Hermes…'}
          onChange={(event) => setText(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Enter' && !event.shiftKey) {
              event.preventDefault()
              submit()
            }
          }}
          disabled={disabled}
          aria-label="Prompt"
        />
        <button
          type="button"
          className="send-button"
          onClick={submit}
          disabled={disabled || !text.trim()}
          aria-label="Send prompt"
          title="Send prompt"
        >
          <ArrowUp size={18} aria-hidden />
        </button>
      </div>
    </div>
  )
}
