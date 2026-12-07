import { describe, expect, it } from 'vitest'
import { chatReducer, initialChatState } from '@renderer/state/chatReducer'
import type { PromptEvent, SessionSnapshot } from '@shared/protocol'

const snapshot: SessionSnapshot = {
  session: {
    id: 'session-1',
    title: 'New chat',
    createdAt: '2026-01-01T00:00:00.000Z',
    updatedAt: '2026-01-01T00:00:00.000Z',
  },
  messages: [],
}

function submit(state = initialChatState) {
  return chatReducer(state, {
    type: 'submitted',
    text: 'hello',
    requestId: 'pending',
    createdAt: '2026-01-01T00:00:00.000Z',
  })
}

function event(state: ReturnType<typeof submit>, value: PromptEvent) {
  return chatReducer(state, { type: 'event', event: value })
}

describe('chat reducer', () => {
  it('appends deltas in arrival order and closes the turn on done', () => {
    let state = chatReducer(initialChatState, { type: 'loaded', snapshot })
    state = submit(state)
    state = event(state, { type: 'start', requestId: 'request-1', sessionId: 'session-1' })
    state = event(state, { type: 'delta', requestId: 'request-1', content: 'Hello' })
    state = event(state, { type: 'delta', requestId: 'request-1', content: ' world' })
    expect(state.messages[1].content).toBe('Hello world')
    expect(state.messages[1].status).toBe('streaming')

    state = event(state, { type: 'done', requestId: 'request-1', sessionId: 'session-1' })
    expect(state.messages[1].status).toBe('complete')
    expect(state.pending).toBeNull()
    expect(state.error).toBeNull()
  })

  it('keeps partial text on a terminal error and exposes the message', () => {
    let state = submit(chatReducer(initialChatState, { type: 'loaded', snapshot }))
    state = event(state, { type: 'start', requestId: 'request-1', sessionId: 'session-1' })
    state = event(state, { type: 'delta', requestId: 'request-1', content: 'partial' })
    state = event(state, {
      type: 'error',
      requestId: 'request-1',
      sessionId: 'session-1',
      code: 'timeout',
      message: 'The turn timed out.',
    })

    expect(state.messages[1].content).toBe('partial')
    expect(state.messages[1].status).toBe('failed')
    expect(state.messages[1].error?.message).toBe('The turn timed out.')
    expect(state.pending).toBeNull()
    expect(state.error).toBe('The turn timed out.')
  })

  it('blocks a second submission while a turn is in flight', () => {
    const first = submit(chatReducer(initialChatState, { type: 'loaded', snapshot }))
    const second = chatReducer(first, {
      type: 'submitted',
      text: 'again',
      requestId: 'pending',
      createdAt: '2026-01-01T00:00:01.000Z',
    })
    expect(second).toBe(first)
    expect(second.messages.filter((message) => message.role === 'user')).toHaveLength(1)
  })

  it('ignores a delta before the start frame', () => {
    const state = submit(chatReducer(initialChatState, { type: 'loaded', snapshot }))
    const next = event(state, {
      type: 'delta',
      requestId: 'request-1',
      content: 'orphan',
    })
    expect(next).toBe(state)
  })

  it('marks the prompt failed when the command itself fails', () => {
    const state = chatReducer(submit(chatReducer(initialChatState, { type: 'loaded', snapshot })), {
      type: 'submitFailed',
      message: 'The server is unreachable.',
    })
    expect(state.pending).toBeNull()
    expect(state.messages[0].status).toBe('failed')
    expect(state.error).toBe('The server is unreachable.')
  })

  it('replaces messages when a session snapshot loads', () => {
    const loaded = chatReducer(initialChatState, {
      type: 'loaded',
      snapshot: {
        ...snapshot,
        messages: [
          {
            id: 'm1',
            role: 'user',
            content: 'saved',
            createdAt: '2026-01-01T00:00:00.000Z',
            status: 'complete',
          },
        ],
      },
    })
    expect(loaded.messages).toHaveLength(1)
    expect(loaded.messages[0].content).toBe('saved')
  })
})
