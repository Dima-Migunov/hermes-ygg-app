import { useEffect, useState } from 'react'
import type { FormEvent } from 'react'
import type { ClientConfig, Identity } from '@shared/protocol'
import { CopyButton } from './CopyButton'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { Textarea } from '@/components/ui/textarea'

interface SettingsPanelProps {
  identity: Identity | null
  config: ClientConfig | null
  onSaveConnect: (config: ClientConfig) => Promise<ClientConfig>
  onCopy: (text: string) => Promise<void>
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error)
}

export function SettingsPanel({ identity, config, onSaveConnect, onCopy }: SettingsPanelProps) {
  const [ticket, setTicket] = useState(config?.ticket ?? '')
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    setTicket(config?.ticket ?? '')
  }, [config])

  const handleSubmit = async (event: FormEvent<HTMLFormElement>): Promise<void> => {
    event.preventDefault()
    if (saving) return
    setSaving(true)
    setError(null)

    try {
      await onSaveConnect({ ticket: ticket.trim() ? ticket.trim() : null })
    } catch (saveError) {
      setError(errorMessage(saveError))
    } finally {
      setSaving(false)
    }
  }

  return (
    <section className="panel" aria-labelledby="settings-heading">
      <h2 id="settings-heading">Connection</h2>

      <div className="identity">
        <span className="field-label">Yggdrasil address</span>
        <output
          className={identity ? 'identity-value' : 'identity-value identity-value--pending'}
          aria-label="Yggdrasil address"
        >
          {identity?.address ?? 'Loading…'}
        </output>
        {identity ? (
          <CopyButton text={identity.address} label="Copy address" onCopy={onCopy} />
        ) : null}
      </div>

      <div className="identity">
        <span className="field-label">Public key</span>
        <output
          className={identity ? 'identity-value identity-key' : 'identity-value identity-value--pending'}
          aria-label="Client public key"
        >
          {identity?.publicKey ?? 'Loading…'}
        </output>
        {identity ? (
          <CopyButton text={identity.publicKey} label="Copy public key" onCopy={onCopy} />
        ) : null}
      </div>

      <p className="field-help">
        The operator must allowlist this public key on the Hermes host with{' '}
        <code>/ygg_allow &lt;public key&gt;</code> before the first prompt.
      </p>

      <form className="settings-form" onSubmit={(event) => void handleSubmit(event)}>
        <Label htmlFor="server-ticket">Server ticket</Label>
        <Textarea
          id="server-ticket"
          rows={2}
          value={ticket}
          onChange={(event) => setTicket(event.target.value)}
          placeholder="ygg://[200:...]:4242?key=..."
          autoComplete="off"
          spellCheck={false}
        />

        <Button type="submit" className="primary-button" disabled={saving}>
          {saving ? 'Saving…' : 'Save & connect'}
        </Button>

        {error ? (
          <p className="form-error" role="alert">
            {error}
          </p>
        ) : null}
      </form>
    </section>
  )
}
