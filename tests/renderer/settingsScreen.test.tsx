import { act, type ReactElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, describe, expect, it } from 'vitest'
import type { ConnectionStatus } from 'hermes-app-common'
import type { ClientConfig, Identity } from '@shared/protocol'
import { SettingsScreen } from '@renderer/components/SettingsScreen'

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true })

const noop = async (): Promise<void> => undefined

const configured: ClientConfig = { ticket: 'ygg://[200:aaa]:4242?key=abc' }

const unconfigured: ClientConfig = { ticket: null }

const identity: Identity = {
  address: '200:1111:2222:3333:4444:5555:6666:7777',
  publicKey: 'a'.repeat(64),
}

async function saveConfig(value: ClientConfig): Promise<ClientConfig> {
  return value
}

let root: Root | null = null
let container: HTMLDivElement | null = null

afterEach(() => {
  act(() => root?.unmount())
  container?.remove()
  root = null
  container = null
})

function screen(
  status: ConnectionStatus = { state: 'disconnected' },
  config: ClientConfig = unconfigured,
): ReactElement {
  return (
    <SettingsScreen
      identity={identity}
      config={config}
      status={status}
      onSaveConnect={saveConfig}
      onCopy={noop}
      onBack={() => undefined}
    />
  )
}

function markup(
  status: ConnectionStatus = { state: 'disconnected' },
  config: ClientConfig = unconfigured,
): string {
  return renderToStaticMarkup(screen(status, config))
}

describe('SettingsScreen', () => {
  it('exposes every connection control and identity detail when no ticket is saved', () => {
    const html = markup()

    expect(html).toContain('>Settings</h2>')
    expect(html).toContain('id="server-ticket"')
    expect(html).toContain('200:1111:2222:3333:4444:5555:6666:7777')
    expect(html).toContain('>Copy address</button>')
    expect(html).toContain('aria-label="Client public key"')
    expect(html).toContain('>Copy public key</button>')
    expect(html).toContain('/ygg_allow')
    expect(html).toContain('Save &amp; connect')
  })

  it('shows the connection state in the Connection block header', () => {
    const html = markup({ state: 'error', message: 'Handshake failed' })

    expect(html).toContain('status-dot--error')
    expect(html).toContain('>Error</span>')
    expect(html).toContain('Handshake failed')
  })

  it('starts collapsed with a saved ticket while the status stays visible', () => {
    const html = markup({ state: 'connected' }, configured)

    expect(html).toContain('hidden=""')
    expect(html).toContain('>Connected</span>')
    expect(html).toContain('id="server-ticket"')
  })

  it('toggles the block from the header and keeps the fields mounted', async () => {
    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)
    await act(async () => {
      root?.render(screen({ state: 'disconnected' }, configured))
    })

    const toggle = container.querySelector<HTMLButtonElement>('.panel-toggle')
    expect(toggle?.getAttribute('aria-expanded')).toBe('false')

    await act(async () => {
      toggle?.click()
    })

    expect(toggle?.getAttribute('aria-expanded')).toBe('true')
    expect(container.querySelector('#connection-panel-content')?.hasAttribute('hidden')).toBe(
      false,
    )
    expect(container.querySelector<HTMLTextAreaElement>('#server-ticket')?.value).toBe(
      configured.ticket,
    )
  })
})
