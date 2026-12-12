import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type {
  DownloadState,
  PromptEvent,
  SessionDeletionResult,
  SessionSnapshot,
  SessionSummary,
  StoredAttachment,
  StoredFileRef,
  ToolCall,
} from '@shared/protocol'
import App from '@renderer/App'

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true })

const sessionA: SessionSummary = {
  id: 'session-a',
  title: 'Session A',
  createdAt: '2026-01-01T00:00:00.000Z',
  updatedAt: '2026-01-01T00:00:01.000Z',
}

const fallback: SessionSummary = {
  id: 'session-new',
  title: 'New chat',
  createdAt: '2026-01-01T00:00:02.000Z',
  updatedAt: '2026-01-01T00:00:02.000Z',
}

interface StoredTurn {
  text: string
  attachments: StoredAttachment[]
  content: string
  toolCalls: ToolCall[]
  files: StoredFileRef[]
  metadata: unknown
}

// The fake backend records what the renderer submits so the test can compare
// the visible transcript with what would be persisted.
const history = new Map<string, StoredTurn>()
let sessions: SessionSummary[] = [sessionA]
let activeSession: SessionSummary = sessionA
let promptListeners = new Set<(event: PromptEvent) => void>()
let downloadListeners = new Set<(state: DownloadState) => void>()
let updaterListener: ((state: unknown) => void) | null = null

const api = vi.hoisted(() => ({
  getIdentity: vi.fn(),
  getConfig: vi.fn(),
  saveConfig: vi.fn(),
  getConnectionStatus: vi.fn(),
  connect: vi.fn(),
  disconnect: vi.fn(),
  listSessions: vi.fn(),
  createSession: vi.fn(),
  activateSession: vi.fn(),
  renameSession: vi.fn(),
  deleteSession: vi.fn(),
  getSession: vi.fn(),
  getActiveSession: vi.fn(),
  getNotices: vi.fn(),
  sendPrompt: vi.fn(),
  cancelPrompt: vi.fn(),
  respondToPrompt: vi.fn(),
  attachmentSupported: vi.fn(),
  attachmentRead: vi.fn(),
  modelsCatalog: vi.fn(),
  selectModel: vi.fn(),
  listDownloads: vi.fn(),
  startDownload: vi.fn(),
  pauseDownload: vi.fn(),
  resumeDownload: vi.fn(),
  cancelDownload: vi.fn(),
  openDownload: vi.fn(),
  saveDownloadAs: vi.fn(),
  copyText: vi.fn(),
  onPromptEvent: vi.fn(),
  onConnectionStatus: vi.fn(),
  onHistoryChanged: vi.fn(),
  onNotice: vi.fn(),
  onDownloadState: vi.fn(),
  checkForUpdate: vi.fn(),
  installUpdate: vi.fn(),
  restartForUpdate: vi.fn(),
  onUpdaterState: vi.fn(),
}))

vi.mock('@renderer/bridge', () => ({ bridge: api }))
vi.mock('@tauri-apps/api/app', () => ({ getVersion: vi.fn(async () => '0.2.2') }))

function snapshot(messages: SessionSnapshot['messages'] = []): SessionSnapshot {
  return { session: activeSession, messages }
}

function turn(sessionId: string): StoredTurn {
  let current = history.get(sessionId)
  if (!current) {
    current = {
      text: '',
      attachments: [],
      content: '',
      toolCalls: [],
      files: [],
      metadata: null,
    }
    history.set(sessionId, current)
  }
  return current
}

function emit(event: PromptEvent): void {
  for (const listener of promptListeners) listener(event)
}

function emitDownload(state: DownloadState): void {
  for (const listener of downloadListeners) listener(state)
}

let root: Root | null = null
let container: HTMLDivElement | null = null

async function mount(): Promise<HTMLDivElement> {
  container = document.createElement('div')
  document.body.append(container)
  root = createRoot(container)
  await act(async () => {
    root?.render(<App />)
  })
  await act(async () => {
    await Promise.resolve()
    await Promise.resolve()
  })
  return container
}

function textarea(element: HTMLElement): HTMLTextAreaElement {
  return element.querySelector<HTMLTextAreaElement>('#composer-input')!
}

function type(element: HTMLElement, value: string): void {
  const field = textarea(element)
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set
  act(() => {
    setter?.call(field, value)
    field.dispatchEvent(new Event('input', { bubbles: true }))
  })
}

async function pressEnter(element: HTMLElement): Promise<void> {
  await act(async () => {
    textarea(element).dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }),
    )
    await Promise.resolve()
    await Promise.resolve()
  })
}

async function flush(): Promise<void> {
  await act(async () => {
    for (let index = 0; index < 10; index += 1) await Promise.resolve()
  })
}

async function attach(element: HTMLElement, file: File): Promise<void> {
  const input = element.querySelector<HTMLInputElement>('.composer input[type="file"]')
  if (!input) throw new Error('file input not found')
  await act(async () => {
    Object.defineProperty(input, 'files', { configurable: true, value: [file] })
    input.dispatchEvent(new Event('change', { bubbles: true }))
  })
  // FileReader resolves asynchronously; wait for the row instead of a fixed delay.
  await vi.waitFor(
    () => expect(element.querySelector('.pending-attachment-name')?.textContent).toBe(file.name),
    { timeout: 5000 },
  )
}

async function click(target: Element | null | undefined): Promise<void> {
  if (!target) throw new Error('missing click target')
  await act(async () => {
    target.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await Promise.resolve()
    await Promise.resolve()
  })
}

function buttonByText(scope: ParentNode, label: string): HTMLButtonElement | undefined {
  return [...scope.querySelectorAll<HTMLButtonElement>('button')].find(
    (button) => button.textContent?.trim() === label,
  )
}

beforeEach(() => {
  vi.clearAllMocks()
  history.clear()
  sessions = [sessionA]
  activeSession = sessionA
  promptListeners = new Set()
  downloadListeners = new Set()
  updaterListener = null
  Element.prototype.scrollIntoView = () => {}
  vi.stubGlobal(
    'requestAnimationFrame',
    (callback: FrameRequestCallback) => window.setTimeout(() => callback(0), 0),
  )
  vi.stubGlobal('cancelAnimationFrame', (id: number) => window.clearTimeout(id))
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe(): void {}
      unobserve(): void {}
      disconnect(): void {}
    },
  )

  api.getIdentity.mockResolvedValue({ address: 'client-address', publicKey: 'client-key' })
  api.getConfig.mockResolvedValue({ ticket: null })
  api.getConnectionStatus.mockResolvedValue({ state: 'connected' })
  api.listSessions.mockImplementation(async () => sessions)
  api.getActiveSession.mockResolvedValue(snapshot())
  api.getNotices.mockResolvedValue([])
  api.modelsCatalog.mockResolvedValue({
    providers: [
      {
        slug: 'test',
        name: 'Test',
        models: ['hermes-test'],
        totalModels: 1,
        isCurrent: true,
      },
    ],
    currentModel: 'hermes-test',
    currentProvider: 'test',
  })
  api.selectModel.mockResolvedValue('')
  api.attachmentSupported.mockResolvedValue(true)
  api.attachmentRead.mockResolvedValue('AQID')
  api.cancelPrompt.mockResolvedValue(true)
  api.respondToPrompt.mockResolvedValue(true)
  api.sendPrompt.mockImplementation(
    async ({ sessionId, text, attachments = [] }: {
      sessionId: string
      text: string
      attachments?: Array<{
        kind: StoredAttachment['kind']
        name: string
        mime: string
        size: number
      }>
    }) => {
      const stored = turn(sessionId)
      stored.text = text
      stored.attachments = attachments.map((attachment) => ({
        id: 'attachment-1',
        kind: attachment.kind,
        name: attachment.name,
        mime: attachment.mime,
        size: attachment.size,
      }))
      return { requestId: 'request-a' }
    },
  )
  api.renameSession.mockImplementation(async (id: string, title: string) => {
    const renamed = { ...activeSession, id, title }
    sessions = sessions.map((entry) => (entry.id === id ? renamed : entry))
    activeSession = renamed
    return renamed
  })
  api.deleteSession.mockImplementation(async (id: string): Promise<SessionDeletionResult> => {
    history.delete(id)
    sessions = [fallback]
    activeSession = fallback
    return {
      sessions,
      activeSession: snapshot(),
      agentSessionDeleted: true,
    }
  })
  api.listDownloads.mockResolvedValue([])
  api.startDownload.mockResolvedValue({
    id: 'file-1',
    toolCallId: 'call-1',
    name: 'report.txt',
    mime: 'text/plain',
    size: 12,
    bytes: 0,
    status: 'offered',
  })
  api.onPromptEvent.mockImplementation((listener: (event: PromptEvent) => void) => {
    promptListeners.add(listener)
    return () => {
      promptListeners.delete(listener)
    }
  })
  api.onDownloadState.mockImplementation((listener: (state: DownloadState) => void) => {
    downloadListeners.add(listener)
    return () => {
      downloadListeners.delete(listener)
    }
  })
  api.onConnectionStatus.mockReturnValue(() => undefined)
  api.onHistoryChanged.mockReturnValue(() => undefined)
  api.onNotice.mockReturnValue(() => undefined)
  api.checkForUpdate.mockResolvedValue({
    phase: 'idle',
    currentVersion: '0.2.2',
    releaseUrl: 'https://github.com/Dima-Migunov/hermes-ygg-app/releases/latest',
  })
  api.onUpdaterState.mockImplementation((listener: (state: unknown) => void) => {
    updaterListener = listener
    return () => undefined
  })
})

afterEach(async () => {
  await act(async () => {
    root?.unmount()
  })
  container?.remove()
  root = null
  container = null
  vi.unstubAllGlobals()
})

describe('renderer end-to-end flow', () => {
  it('runs prompt, tool, attachment, UI answer, download, rename, and delete', async () => {
    const element = await mount()
    await attach(element, new File(['abc'], 'notes.txt', { type: 'text/plain' }))
    expect(element.querySelector('.pending-attachment-name')?.textContent).toBe('notes.txt')

    type(element, 'summarize the note')
    await pressEnter(element)
    await flush()

    expect(api.sendPrompt).toHaveBeenCalledWith({
      sessionId: 'session-a',
      text: 'summarize the note',
      attachments: [
        expect.objectContaining({ kind: 'file', name: 'notes.txt', size: 3 }),
      ],
    })
    expect(turn('session-a').text).toBe('summarize the note')
    expect(turn('session-a').attachments[0]?.name).toBe('notes.txt')

    await act(async () => {
      emit({ type: 'start', requestId: 'request-a', sessionId: 'session-a' })
      emit({
        type: 'tool',
        requestId: 'request-a',
        sessionId: 'session-a',
        id: 'call-1',
        name: 'prompt_user',
        arguments: { question: 'Include the appendix?', choices: ['Yes', 'No'] },
        truncated: false,
        lineIndex: -1,
        mode: 'prompt_user',
      })
      emit({
        type: 'tool_wait',
        requestId: 'request-a',
        sessionId: 'session-a',
        uiRequestId: 'ui-1',
        toolCallId: 'call-1',
        responseType: 'answer',
      })
      emit({ type: 'delta', requestId: 'request-a', content: 'Reading the note. ' })
    })
    await flush()

    const choices = element.querySelectorAll<HTMLButtonElement>('button[data-aui="button"]')
    expect(choices).toHaveLength(2)
    await click(choices[1])
    await flush()

    expect(api.respondToPrompt).toHaveBeenCalledWith({
      requestId: 'ui-1',
      toolCallId: 'call-1',
      responseType: 'answer',
      payload: { value: 'No' },
    })
    expect(element.textContent).toContain('Answered: No')

    await act(async () => {
      emit({
        type: 'tool_result',
        requestId: 'request-a',
        sessionId: 'session-a',
        uiRequestId: 'ui-1',
        toolCallId: 'call-1',
        result: { value: 'No' },
      })
      emit({ type: 'delta', requestId: 'request-a', content: 'The note says abc.' })
      emit({
        type: 'file_ref',
        requestId: 'request-a',
        sessionId: 'session-a',
        id: 'file-1',
        toolCallId: 'call-1',
        name: 'report.txt',
        mime: 'text/plain',
        size: 12,
      })
      emit({
        type: 'done',
        requestId: 'request-a',
        sessionId: 'session-a',
        metadata: {
          schema: 1,
          generated_at: '2026-01-01T00:00:00Z',
          latency_ms: 12,
          model: 'hermes-test',
        },
      })
    })
    await flush()

    expect(element.textContent).toContain('Reading the note. The note says abc.')
    expect(element.querySelector('.served-file-name')?.textContent).toBe('report.txt')
    expect(element.textContent).toContain('Answered: No')

    const storedTurn = turn('session-a')
    storedTurn.content = 'Reading the note. The note says abc.'
    storedTurn.toolCalls = [
      {
        id: 'call-1',
        name: 'prompt_user',
        arguments: { question: 'Include the appendix?', choices: ['Yes', 'No'] },
        lineIndex: -1,
        mode: 'prompt_user',
      },
    ]
    storedTurn.files = [
      {
        id: 'file-1',
        toolCallId: 'call-1',
        name: 'report.txt',
        mime: 'text/plain',
        size: 12,
      },
    ]
    storedTurn.metadata = {
      schema: 1,
      generated_at: '2026-01-01T00:00:00Z',
      latency_ms: 12,
      model: 'hermes-test',
    }

    const download = buttonByText(element, 'Download')
    expect(download).toBeDefined()
    await click(download)
    expect(api.startDownload).toHaveBeenCalledWith('file-1')

    await act(async () => {
      emitDownload({
        id: 'file-1',
        toolCallId: 'call-1',
        name: 'report.txt',
        mime: 'text/plain',
        size: 12,
        bytes: 6,
        status: 'downloading',
      })
    })
    await flush()
    expect(element.textContent).toContain('Downloading 50%')

    await act(async () => {
      emitDownload({
        id: 'file-1',
        toolCallId: 'call-1',
        name: 'report.txt',
        mime: 'text/plain',
        size: 12,
        bytes: 12,
        status: 'complete',
      })
    })
    await flush()
    expect(element.textContent).toContain('Downloaded')
    expect(buttonByText(element, 'Open')).toBeDefined()

    const trigger = element.querySelector<HTMLButtonElement>('.session-actions-trigger')
    await click(trigger)
    await click(element.querySelector('[aria-label="Rename session"]'))
    const renameInput = element.querySelector<HTMLInputElement>('.session-rename-input')
    if (!renameInput) throw new Error('rename input not found')
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set
    await act(async () => {
      setter?.call(renameInput, 'Renamed chat')
      renameInput.dispatchEvent(new Event('input', { bubbles: true }))
      renameInput.closest('form')?.dispatchEvent(
        new Event('submit', { bubbles: true, cancelable: true }),
      )
      await Promise.resolve()
    })
    await flush()

    expect(api.renameSession).toHaveBeenCalledWith('session-a', 'Renamed chat')
    expect(element.querySelector('.session-title')?.textContent).toBe('Renamed chat')
    expect(turn('session-a').text).toBe('summarize the note')
    expect(turn('session-a').files[0]?.name).toBe('report.txt')

    expect(element.querySelector('.session-working')).toBeNull()
    const renamedTrigger = element.querySelector<HTMLButtonElement>('.session-actions-trigger')
    expect(renamedTrigger?.disabled).toBe(false)
    expect(renamedTrigger?.getAttribute('aria-expanded')).toBe('true')
    const deleteButton = element.querySelector<HTMLButtonElement>('[aria-label="Delete session"]')
    expect(deleteButton?.disabled).toBe(false)
    await click(deleteButton)
    await click(element.querySelector('.session-delete-confirm-button'))
    await flush()

    expect(api.deleteSession).toHaveBeenCalledWith('session-a')
    expect(history.has('session-a')).toBe(false)
    expect(element.querySelector('.session-title')?.textContent).toBe('New chat')
    expect(element.textContent).toContain('No messages yet')
  })

  it('keeps an active response running when an update becomes available', async () => {
    const element = await mount()
    type(element, 'long answer')
    await pressEnter(element)
    await flush()

    await act(async () => {
      emit({ type: 'start', requestId: 'request-a', sessionId: 'session-a' })
      emit({ type: 'delta', requestId: 'request-a', content: 'partial' })
    })
    await flush()
    expect(element.textContent).toContain('partial')

    await act(async () => {
      updaterListener?.({
        phase: 'available',
        version: '0.3.0',
        currentVersion: '0.2.2',
        releaseUrl: 'https://github.com/Dima-Migunov/hermes-ygg-app/releases/latest',
      })
    })
    await flush()
    expect(element.textContent).toContain('Version 0.3.0 is available.')

    await act(async () => {
      emit({ type: 'delta', requestId: 'request-a', content: ' answer' })
      emit({ type: 'done', requestId: 'request-a', sessionId: 'session-a' })
    })
    await flush()

    expect(element.textContent).toContain('partial answer')
    expect(api.cancelPrompt).not.toHaveBeenCalled()
  })
})
