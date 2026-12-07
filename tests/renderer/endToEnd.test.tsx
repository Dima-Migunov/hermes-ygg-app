import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { IpcApi } from '@shared/ipc'
import type { PromptEvent, SessionSnapshot, SessionSummary } from '@shared/protocol'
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

const summary: SessionSummary = {
  id: 'session-1',
  title: 'New chat',
  createdAt: '2026-01-01T00:00:00.000Z',
  updatedAt: '2026-01-01T00:00:00.000Z',
}

function emptySnapshot(): SessionSnapshot {
  return { session: summary, messages: [] }
}

function completedSnapshot(): SessionSnapshot {
  return {
    session: { ...summary, title: 'Hello' },
    messages: [
      {
        id: 'user-1',
        role: 'user',
        content: 'Hello',
        createdAt: '2026-01-01T00:00:00.000Z',
        status: 'complete',
      },
      {
        id: 'assistant-1',
        role: 'assistant',
        content: 'Hello Yggdrasil',
        createdAt: '2026-01-01T00:00:01.000Z',
        status: 'complete',
      },
    ],
  }
}

describe('end-to-end prompt flow', () => {
  it('streams a prompt through sendPrompt into the assistant message', async () => {
    let emit: ((event: PromptEvent) => void) | null = null
    let snapshot = emptySnapshot()

    const api: IpcApi = {
      getIdentity: vi.fn().mockResolvedValue({ address: '200::1', publicKey: 'ab' }),
      getConfig: vi.fn().mockResolvedValue({ ticket: 'ygg://ticket' }),
      saveConfig: vi.fn().mockResolvedValue({ ticket: 'ygg://ticket' }),
      getConnectionStatus: vi.fn().mockResolvedValue({ state: 'connected' }),
      connect: vi.fn().mockResolvedValue({ state: 'connected' }),
      disconnect: vi.fn().mockResolvedValue(undefined),
      listSessions: vi.fn().mockResolvedValue([summary]),
      createSession: vi.fn().mockResolvedValue(summary),
      activateSession: vi.fn().mockImplementation(async () => snapshot),
      getSession: vi.fn().mockImplementation(async () => snapshot),
      sendPrompt: vi.fn().mockImplementation(async () => {
        emit?.({ type: 'start', requestId: 'request-1', sessionId: 'session-1' })
        emit?.({ type: 'delta', requestId: 'request-1', content: 'Hello ' })
        emit?.({ type: 'delta', requestId: 'request-1', content: 'Yggdrasil' })
        snapshot = completedSnapshot()
        emit?.({ type: 'done', requestId: 'request-1', sessionId: 'session-1' })
        return { requestId: 'request-1' }
      }),
      modelsCatalog: vi.fn().mockResolvedValue({
        providers: [],
        currentModel: '',
        currentProvider: '',
      }),
      selectModel: vi.fn().mockResolvedValue(''),
      onPromptEvent: vi.fn().mockImplementation((handler: (event: PromptEvent) => void) => {
        emit = handler
        return () => undefined
      }),
      onConnectionStatus: vi.fn().mockReturnValue(() => undefined),
      onHistoryChanged: vi.fn().mockReturnValue(() => undefined),
    }

    let latest: ReturnType<typeof useChatController> | null = null
    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)
    act(() => root?.render(<Probe api={api} onReady={(chat) => (latest = chat)} />))
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0))
    })

    await act(async () => {
      await latest?.sendPrompt('Hello')
      await new Promise((resolve) => setTimeout(resolve, 0))
    })

    const text = document.querySelector('[data-testid="messages"]')?.textContent ?? ''
    expect(text).toContain('Hello Yggdrasil')
    expect(document.querySelector('[data-testid="in-flight"]')?.textContent).toBe('no')
    expect(document.querySelector('[data-testid="status"]')?.textContent).toBe('connected')
  })
})

function Probe({
  api,
  onReady,
}: {
  api: IpcApi
  onReady: (chat: ReturnType<typeof useChatController>) => void
}) {
  const chat = useChatController(api)
  onReady(chat)
  return (
    <div>
      <span data-testid="in-flight">{chat.inFlight ? 'yes' : 'no'}</span>
      <span data-testid="status">{chat.status.state}</span>
      <span data-testid="messages">
        {chat.messages.map((message) => `${message.role}:${message.content}`).join('|')}
      </span>
    </div>
  )
}
