import {
  fromThreadMessageLike,
  type ChatModelRunOptions,
  type ChatModelRunResult,
  type ThreadMessageLike,
} from '@assistant-ui/react'
import type { IpcApi } from '@shared/ipc'
import type { PromptEvent, StoredMessage } from 'hermes-app-common'
import { describe, expect, it, vi } from 'vitest'
import { createChatModelAdapter } from '@renderer/chatModelAdapter'
import { chatReducer, createInitialChatState, type ChatState } from 'hermes-app-common'
import { readWorkCounts, resetWorkCounts } from './workCounter'

type PromptBridge = Pick<IpcApi, 'sendPrompt' | 'cancelPrompt' | 'onPromptEvent'>

const initialChatState = createInitialChatState()

const DELTAS = 400
const TOOL_CALLS = 5
const PREVIEWED_SESSIONS = 5
const FULL_TRANSCRIPT = 50

function fakeBridge() {
  let handler: ((event: PromptEvent) => void) | null = null
  const sendPrompt = vi.fn<PromptBridge['sendPrompt']>(async () => ({ requestId: 'request-1' }))
  const cancelPrompt = vi.fn<PromptBridge['cancelPrompt']>(async () => true)
  const onPromptEvent = vi.fn<PromptBridge['onPromptEvent']>((next) => {
    handler = next
    return () => undefined
  })
  return {
    api: { sendPrompt, cancelPrompt, onPromptEvent } as PromptBridge,
    emit(event: PromptEvent): void {
      if (!handler) throw new Error('The prompt listener was not registered.')
      handler(event)
    },
  }
}

function runOptions(content: ThreadMessageLike['content'] = 'hello'): ChatModelRunOptions {
  const user = fromThreadMessageLike({ role: 'user', id: 'user-1', content }, 'user-1', {
    type: 'complete',
    reason: 'unknown',
  })
  return {
    messages: [user],
    runConfig: {},
    abortSignal: new AbortController().signal,
    context: {} as ChatModelRunOptions['context'],
    unstable_getMessage: () => user,
  }
}

async function collect(stream: AsyncGenerator<ChatModelRunResult, void>): Promise<void> {
  for await (const _update of stream) void _update
}

async function streamOnceAndCountBuilds(): Promise<number> {
  resetWorkCounts()
  const bridge = fakeBridge()
  const adapter = createChatModelAdapter(bridge.api, 'session-a')
  const running = collect(adapter.run(runOptions()))
  // Let the run register its listener and send the prompt before events arrive.
  await Promise.resolve()

  bridge.emit({ requestId: 'request-1', type: 'start', sessionId: 'session-a' })
  for (let call = 0; call < TOOL_CALLS; call += 1) {
    bridge.emit({
      requestId: 'request-1',
      type: 'tool',
      sessionId: 'session-a',
      id: `call-${call}`,
      name: 'search',
      arguments: { query: `docs ${call}`, limit: call },
      truncated: false,
      lineIndex: call,
    })
  }
  for (let delta = 0; delta < DELTAS; delta += 1) {
    bridge.emit({ requestId: 'request-1', type: 'delta', content: `tok${delta} ` })
  }
  bridge.emit({ requestId: 'request-1', type: 'done', sessionId: 'session-a' })
  await running
  return readWorkCounts().contentBuilds
}

function deltaState(messageCount: number): ChatState {
  const messages: StoredMessage[] = []
  for (let index = 0; index < messageCount - 1; index += 1) {
    messages.push({
      id: `message-${index}`,
      role: 'user',
      content: `earlier message ${index}`,
      createdAt: '2026-01-01T00:00:00.000Z',
      status: 'complete',
    })
  }
  messages.push({
    id: 'assistant-request-1',
    role: 'assistant',
    content: '',
    createdAt: '2026-01-01T00:00:00.000Z',
    status: 'streaming',
  })
  return {
    ...initialChatState,
    sessions: [
      {
        id: 'session-a',
        title: 'Session A',
        createdAt: '2026-01-01T00:00:00.000Z',
        updatedAt: '2026-01-01T00:00:00.000Z',
      },
    ],
    activeSessionId: 'session-a',
    activeRequestId: 'request-1',
    activeRequestSessionId: 'session-a',
    activeAssistantId: 'assistant-request-1',
    generating: true,
    transcripts: { 'session-a': messages },
    transcriptOrder: ['session-a'],
  }
}

function previewedState(): ChatState {
  let state = initialChatState
  for (let index = 0; index < PREVIEWED_SESSIONS; index += 1) {
    state = chatReducer(state, { type: 'preview/sent', sessionId: `session-${index}`, text: 'hi' })
  }
  return chatReducer(state, {
    type: 'preview/prompt-event',
    event: { requestId: 'request-1', type: 'start', sessionId: 'session-0' },
  })
}

function countPreviewSweeps(): number {
  resetWorkCounts()
  let state = previewedState()
  for (let delta = 0; delta < DELTAS; delta += 1) {
    state = chatReducer(state, {
      type: 'preview/prompt-event',
      event: { requestId: 'request-1', type: 'delta', content: `tok${delta} ` },
    })
  }
  expect(Object.keys(state.sessionPreviews)).toHaveLength(PREVIEWED_SESSIONS)
  return readWorkCounts().previewEntriesSwept
}

function countDeltaArraySteps(): number {
  resetWorkCounts()
  let state = deltaState(FULL_TRANSCRIPT)
  for (let delta = 0; delta < DELTAS; delta += 1) {
    state = chatReducer(state, {
      type: 'prompt/delta',
      requestId: 'request-1',
      chunks: [`tok${delta} `],
      createdAt: '2026-01-01T00:00:00.000Z',
    })
  }
  const messages = state.transcripts['session-a'] ?? []
  expect(messages).toHaveLength(FULL_TRANSCRIPT)
  expect(messages.at(-1)?.content.startsWith('tok0 ')).toBe(true)
  return readWorkCounts().deltaArraySteps
}

describe('streaming work counters', () => {
  it('records the delta array work for a 400-delta stream over 50 messages', () => {
    const steps = countDeltaArraySteps()
    console.log(
      `[work] deltaArraySteps for ${DELTAS} deltas over ${FULL_TRANSCRIPT} messages: ${steps}`,
    )
    expect(steps).toBeGreaterThan(0)
  })

  it('records the assistant content rebuild count for a 400-delta stream', async () => {
    const builds = await streamOnceAndCountBuilds()
    console.log(`[work] contentBuilds for ${DELTAS} deltas / ${TOOL_CALLS} tool calls: ${builds}`)
    expect(builds).toBeGreaterThan(0)
  })

  it('records the preview sweep count for 400 deltas across five sessions', () => {
    const swept = countPreviewSweeps()
    console.log(`[work] previewEntriesSwept for ${DELTAS} deltas: ${swept}`)
    expect(swept).toBeGreaterThan(0)
  })
})
