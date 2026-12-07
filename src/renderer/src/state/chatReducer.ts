import type { PromptEvent, SessionSnapshot, StoredMessage } from '@shared/protocol'

export interface ChatState {
  messages: StoredMessage[]
  /** The in-flight request id, or "pending" until the server start frame arrives. */
  pending: string | null
  error: string | null
}

export const initialChatState: ChatState = { messages: [], pending: null, error: null }

export type ChatAction =
  | { type: 'loaded'; snapshot: SessionSnapshot }
  | { type: 'submitted'; text: string; requestId: 'pending'; createdAt: string }
  | { type: 'submitFailed'; message: string }
  | { type: 'event'; event: PromptEvent }

function assistantId(requestId: string): string {
  return `assistant-${requestId}`
}

function completeAssistant(
  messages: StoredMessage[],
  requestId: string,
  status: StoredMessage['status'],
  error?: StoredMessage['error'],
): StoredMessage[] {
  return messages.map((message) =>
    message.id === assistantId(requestId) ? { ...message, status, ...(error ? { error } : {}) } : message,
  )
}

export function chatReducer(state: ChatState, action: ChatAction): ChatState {
  switch (action.type) {
    case 'loaded':
      return { messages: action.snapshot.messages, pending: null, error: null }

    case 'submitted': {
      if (state.pending !== null) return state
      const user: StoredMessage = {
        id: `user-${action.createdAt}`,
        role: 'user',
        content: action.text,
        createdAt: action.createdAt,
        status: 'complete',
      }
      return { messages: [...state.messages, user], pending: 'pending', error: null }
    }

    case 'submitFailed':
      return {
        ...state,
        pending: null,
        error: action.message,
        messages: state.messages.map((message) =>
          message.role === 'user' && message.status === 'complete'
            ? { ...message, status: 'failed', error: { code: 'prompt', message: action.message } }
            : message,
        ),
      }

    case 'event': {
      const { event } = action
      switch (event.type) {
        case 'start': {
          const existing = state.messages.find((message) => message.id === assistantId(event.requestId))
          if (existing) return { ...state, pending: event.requestId }
          const assistant: StoredMessage = {
            id: assistantId(event.requestId),
            role: 'assistant',
            content: '',
            createdAt: new Date().toISOString(),
            status: 'streaming',
          }
          return {
            ...state,
            pending: event.requestId,
            error: null,
            messages: [...state.messages, assistant],
          }
        }

        case 'delta': {
          // Deltas only apply to the assistant message created by a start frame.
          if (!state.messages.some((message) => message.id === assistantId(event.requestId))) {
            return state
          }
          return {
            ...state,
            messages: state.messages.map((message) =>
              message.id === assistantId(event.requestId)
                ? { ...message, content: message.content + event.content }
                : message,
            ),
          }
        }

        case 'done':
          return {
            messages: completeAssistant(state.messages, event.requestId, 'complete'),
            pending: null,
            error: null,
          }

        case 'error':
          return {
            messages: completeAssistant(state.messages, event.requestId, 'failed', {
              code: event.code,
              message: event.message,
            }),
            pending: null,
            error: event.message,
          }
      }
    }
  }
}
