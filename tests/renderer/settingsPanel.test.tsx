import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { ClientConfig, ConnectionStatus, Identity } from '@shared/protocol'
import { SettingsPanel } from '@renderer/components/SettingsPanel'
import { setPreference } from '@renderer/theme'

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true })

let root: Root | null = null
let container: HTMLDivElement | null = null
const writeText = vi.fn().mockResolvedValue(undefined)

beforeEach(() => {
  Object.defineProperty(navigator, 'clipboard', {
    value: { writeText },
    configurable: true,
  })
  writeText.mockClear()
})

afterEach(() => {
  act(() => root?.unmount())
  container?.remove()
  root = null
  container = null
  setPreference('system')
})

function render(element: React.ReactElement): HTMLDivElement {
  container = document.createElement('div')
  document.body.append(container)
  root = createRoot(container)
  act(() => root?.render(element))
  return container
}

const identity: Identity = {
  address: '202:24ae:c219:8a4a:de94:eae2:b97e:ac87',
  publicKey: '3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29',
}

function panel({
  config = { ticket: null },
  status = { state: 'disconnected' } as ConnectionStatus,
  onSaveTicket = vi.fn().mockResolvedValue(null),
} = {}): HTMLDivElement {
  return render(
    <SettingsPanel
      identity={identity}
      config={config as ClientConfig}
      status={status}
      onSaveTicket={onSaveTicket}
      onConnect={vi.fn()}
      onDisconnect={vi.fn()}
    />,
  )
}

async function click(selector: string): Promise<void> {
  const button = document.querySelector(selector) as HTMLButtonElement
  await act(async () => {
    button.click()
  })
}

describe('settings panel', () => {
  it('copies the client address', async () => {
    panel()
    await click('[aria-label="Copy client address"]')
    expect(writeText).toHaveBeenCalledWith(identity.address)
    expect(document.body.textContent).toContain('Copied')
  })

  it('copies the full public key and explains the allowlist step', async () => {
    panel()
    expect(document.body.textContent).toContain('/ygg_allow')
    await click('[aria-label="Copy client public key"]')
    expect(writeText).toHaveBeenCalledWith(identity.publicKey)
    expect(writeText.mock.calls[0][0]).toHaveLength(64)
  })

  it('shows a validation message from a rejected save', async () => {
    const onSaveTicket = vi.fn().mockResolvedValue('The ticket address does not match its public key.')
    panel({ onSaveTicket })
    await click('.primary-button')
    expect(document.body.textContent).toContain('does not match')
  })

  it('confirms a saved ticket', async () => {
    panel()
    await click('.primary-button')
    expect(document.body.textContent).toContain('Ticket saved.')
  })

  it('switches between system, light, and dark themes', () => {
    panel()
    const option = (label: string) =>
      Array.from(document.querySelectorAll<HTMLButtonElement>('.theme-option')).find(
        (button) => button.textContent === label,
      )

    act(() => {
      option('Light')?.click()
    })
    expect(document.documentElement.dataset.theme).toBe('light')
    expect(document.documentElement.dataset.palette).toBe('light')
    expect(option('Light')?.getAttribute('aria-pressed')).toBe('true')

    act(() => {
      option('Dark')?.click()
    })
    expect(document.documentElement.dataset.theme).toBe('dark')
    expect(document.documentElement.dataset.palette).toBe('dark')

    act(() => {
      option('System')?.click()
    })
    expect(document.documentElement.dataset.theme).toBe('system')
  })

  it('reflects every connection state', () => {    for (const state of ['disconnected', 'connecting', 'connected', 'error'] as const) {
      panel({ status: { state } })
      const label =
        state === 'disconnected'
          ? 'Disconnected'
          : state === 'connecting'
            ? 'Connecting'
            : state === 'connected'
              ? 'Connected'
              : 'Connection error'
      expect(document.body.textContent).toContain(label)
      act(() => root?.unmount())
      container?.remove()
      root = null
      container = null
    }
  })
})
