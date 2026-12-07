import { useEffect, useState } from 'react'
import type { ClientConfig, ConnectionStatus, Identity } from '@shared/protocol'
import { CopyButton } from './CopyButton'
import { StatusIndicator } from './StatusIndicator'
import { setPreference, THEME_LABELS, useTheme, type ThemePreference } from '../theme'

export function SettingsPanel({
  identity,
  config,
  status,
  onSaveTicket,
  onConnect,
  onDisconnect,
}: {
  identity: Identity | null
  config: ClientConfig
  status: ConnectionStatus
  onSaveTicket: (ticket: string) => Promise<string | null>
  onConnect: () => void
  onDisconnect: () => void
}): React.JSX.Element {
  const [ticket, setTicket] = useState(config.ticket ?? '')
  const [message, setMessage] = useState<string | null>(null)
  const [saved, setSaved] = useState(false)
  const theme = useTheme()

  useEffect(() => {
    setTicket(config.ticket ?? '')
  }, [config.ticket])

  async function save(): Promise<void> {
    setSaved(false)
    const error = await onSaveTicket(ticket)
    setMessage(error)
    setSaved(error === null)
  }

  return (
    <div className="settings-panel">
      <section className="settings-section">
        <h2>Appearance</h2>
        <div className="theme-options" role="group" aria-label="Theme">
          {(Object.keys(THEME_LABELS) as ThemePreference[]).map((preference) => (
            <button
              key={preference}
              type="button"
              className={`theme-option${theme === preference ? ' theme-option-active' : ''}`}
              aria-pressed={theme === preference}
              onClick={() => setPreference(preference)}
            >
              {THEME_LABELS[preference]}
            </button>
          ))}
        </div>
      </section>

      <section className="settings-section">
        <h2>Client identity</h2>
        <p className="settings-copy">
          The operator must allowlist this public key on the Hermes host with{' '}
          <code>/ygg_allow &lt;public key&gt;</code> before the first prompt.
        </p>
        <div className="identity-field">
          <span className="identity-label">Yggdrasil address</span>
          <code className="identity-value">{identity?.address ?? 'Unavailable'}</code>
          {identity && <CopyButton value={identity.address} label="client address" />}
        </div>
        <div className="identity-field">
          <span className="identity-label">Public key</span>
          <code className="identity-value identity-key">{identity?.publicKey ?? 'Unavailable'}</code>
          {identity && <CopyButton value={identity.publicKey} label="client public key" />}
        </div>
      </section>

      <section className="settings-section">
        <h2>Server ticket</h2>
        <label className="ticket-label" htmlFor="ticket">
          Ticket
        </label>
        <textarea
          id="ticket"
          className="ticket-input"
          rows={2}
          value={ticket}
          placeholder="ygg://[200:...]:4242?key=..."
          onChange={(event) => {
            setTicket(event.target.value)
            setMessage(null)
            setSaved(false)
          }}
        />
        <div className="settings-actions">
          <button type="button" className="primary-button" onClick={() => void save()}>
            Save ticket
          </button>
          {status.state === 'connected' ? (
            <button type="button" className="secondary-button" onClick={onDisconnect}>
              Disconnect
            </button>
          ) : (
            <button type="button" className="secondary-button" onClick={onConnect}>
              Connect
            </button>
          )}
        </div>
        {message && (
          <p className="settings-error" role="alert">
            {message}
          </p>
        )}
        {saved && (
          <p className="settings-saved" role="status">
            Ticket saved.
          </p>
        )}
      </section>

      <section className="settings-section">
        <h2>Connection</h2>
        <div className="connection-row">
          <StatusIndicator status={status} />
          {status.message && <p className="connection-message">{status.message}</p>}
        </div>
      </section>
    </div>
  )
}
