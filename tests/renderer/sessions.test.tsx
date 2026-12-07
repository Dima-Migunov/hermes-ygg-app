import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { IpcApi } from '@shared/ipc'
import type { SessionSnapshot, SessionSummary } from '@shared/protocol'
import { useChatController } from '@renderer/useChatController'

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true })

let root: Root | null = null
let container: HTMLDivElement | null = null

afterEach(() => {
  act(() => root?.unmount())
  container?.remove()
  root = null
  container = null
})

function summary(id: string, title: string): SessionSummary {
  return {
    id,
    title,
    createdAt: '2026-01-01T00:00:00.000Z',
    updatedAt: '2026-01-01T00:00:00.000Z',
  }
}

function snapshot(id: string, title: string): SessionSnapshot {
  return {
    session: summary(id, title),
    messages: [
      {
        id: `${id}-message`,
        role: 'user',
        content: `Message in ${title}`,
        createdAt: '2026-01-01T00:00:00.000Z',
        status: 'complete',
      },
    ],
  }
}

function mockApi(overrides: Partial<IpcApi> = {}): IpcApi {
  const snapshots: Record<string, SessionSnapshot> = {
    a: snapshot('a', 'Chat A'),
    b: snapshot('b', 'Chat B'),
  }
  return {
    getIdentity: vi.fn().mockResolvedValue({ address: '200::1', publicKey: 'ab' }),
    getConfig: vi.fn().mockResolvedValue({ ticket: 'ygg://ticket' }),
    saveConfig: vi.fn().mockResolvedValue({ ticket: 'ygg://ticket' }),
    getConnectionStatus: vi.fn().mockResolvedValue({ state: 'connected' }),
    connect: vi.fn().mockResolvedValue({ state: 'connected' }),
    disconnect: vi.fn().mockResolvedValue(undefined),
    listSessions: vi.fn().mockResolvedValue([summary('a', 'Chat A'), summary('b', 'Chat B')]),
    createSession: vi.fn().mockResolvedValue(summary('c', 'New chat')),
    activateSession: vi.fn().mockImplementation(async (id: string) => snapshots[id] ?? snapshot(id, 'New chat')),
    getSession: vi.fn().mockImplementation(async (id: string) => snapshots[id] ?? snapshot(id, 'New chat')),
    sendPrompt: vi.fn().mockResolvedValue({ requestId: 'request-1' }),
    modelsCatalog: vi.fn().mockResolvedValue({
      providers: [],
      currentModel: '',
      currentProvider: '',
    }),
    selectModel: vi.fn().mockResolvedValue(''),
    onPromptEvent: vi.fn().mockReturnValue(() => undefined),
    onConnectionStatus: vi.fn().mockReturnValue(() => undefined),
    onHistoryChanged: vi.fn().mockReturnValue(() => undefined),
    ...overrides,
  }
}

function Probe({ api, onReady }: { api: IpcApi; onReady: (chat: ReturnType<typeof useChatController>) => void }) {
  const chat = useChatController(api)
  onReady(chat)
  return (
    <div>
      <span data-testid="active">{chat.snapshot?.session.id ?? 'none'}</span>
      <span data-testid="title">{chat.snapshot?.session.title ?? 'none'}</span>
      <span data-testid="in-flight">{chat.inFlight ? 'yes' : 'no'}</span>
      <span data-testid="status">{chat.status.state}</span>
    </div>
  )
}

async function flush(): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 0))
  })
}

describe('chat controller sessions', () => {
  it('restores the most recent session on startup', async () => {
    const api = mockApi()
    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)
    act(() => root?.render(<Probe api={api} onReady={() => undefined} />))
    await flush()

    expect(document.querySelector('[data-testid="active"]')?.textContent).toBe('a')
    expect(document.querySelector('[data-testid="title"]')?.textContent).toBe('Chat A')
    expect(api.getSession).toHaveBeenCalledWith('a')
    expect(document.querySelector('[data-testid="status"]')?.textContent).toBe('connected')
  })

  it('switches sessions through the bridge', async () => {
    const api = mockApi()
    let latest: ReturnType<typeof useChatController> | null = null
    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)
    act(() => root?.render(<Probe api={api} onReady={(chat) => (latest = chat)} />))
    await flush()

    await act(async () => {
      await latest?.selectSession('b')
    })
    expect(api.activateSession).toHaveBeenCalledWith('b')
    expect(document.querySelector('[data-testid="active"]')?.textContent).toBe('b')
  })

  it('creates a new chat and selects it', async () => {
    const api = mockApi({
      createSession: vi.fn().mockResolvedValue(summary('c', 'New chat')),
      getSession: vi.fn().mockResolvedValue(snapshot('c', 'New chat')),
    })
    let latest: ReturnType<typeof useChatController> | null = null
    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)
    act(() => root?.render(<Probe api={api} onReady={(chat) => (latest = chat)} />))
    await flush()

    await act(async () => {
      await latest?.newChat()
    })
    expect(api.createSession).toHaveBeenCalled()
    expect(document.querySelector('[data-testid="title"]')?.textContent).toBe('New chat')
  })

  it('restores a session created on first launch', async () => {
    const api = mockApi({
      listSessions: vi.fn().mockResolvedValue([]),
      createSession: vi.fn().mockResolvedValue(summary('first', 'New chat')),
      getSession: vi.fn().mockResolvedValue(snapshot('first', 'New chat')),
    })
    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)
    act(() => root?.render(<Probe api={api} onReady={() => undefined} />))
    await flush()
    expect(api.createSession).toHaveBeenCalled()
    expect(document.querySelector('[data-testid="active"]')?.textContent).toBe('first')
  })
})
