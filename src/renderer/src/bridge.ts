import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import type { IpcApi, PromptSubmission } from '@shared/ipc'
import type {
  ClientConfig,
  ConnectionStatus,
  Identity,
  ModelCatalog,
  PromptEvent,
  SessionSnapshot,
  SessionSummary,
} from '@shared/protocol'

const EVENTS = {
  promptEvent: 'prompt:event',
  connectionStatusChanged: 'connection:status-changed',
  historyChanged: 'history:changed',
} as const

const CONNECTION_STATES = new Set(['disconnected', 'connecting', 'connected', 'error'])
const MESSAGE_ROLES = new Set(['user', 'assistant'])
const MESSAGE_STATUSES = new Set(['complete', 'streaming', 'failed', 'interrupted'])

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function requireString(value: unknown, name: string): string {
  if (typeof value !== 'string') throw new TypeError(`${name} must be a string.`)
  return value
}

function requireNonEmptyString(value: unknown, name: string): string {
  const text = requireString(value, name)
  if (text.length === 0) throw new TypeError(`${name} must not be empty.`)
  return text
}

function requireNullableString(value: unknown, name: string): string | null {
  if (value === null || value === undefined) return null
  if (typeof value !== 'string') throw new TypeError(`${name} must be a string or null.`)
  return value
}

function requireIdentity(value: unknown): Identity {
  if (!isRecord(value)) throw new TypeError('identity must be an object.')
  return {
    address: requireNonEmptyString(value.address, 'identity.address'),
    publicKey: requireNonEmptyString(value.publicKey, 'identity.publicKey'),
  }
}

function requireConfig(value: unknown): ClientConfig {
  if (!isRecord(value) || !('ticket' in value)) {
    throw new TypeError('config.ticket is required and must be a string or null.')
  }
  return { ticket: requireNullableString(value.ticket, 'config.ticket') }
}

function requireConnectionStatus(value: unknown): ConnectionStatus {
  if (!isRecord(value)) throw new TypeError('connection status must be an object.')
  const state = requireString(value.state, 'connection.state')
  if (!CONNECTION_STATES.has(state)) {
    throw new TypeError('connection.state is invalid.')
  }
  const message = value.message
  if (message !== undefined && typeof message !== 'string') {
    throw new TypeError('connection.message must be a string.')
  }
  return {
    state: state as ConnectionStatus['state'],
    ...(message === undefined ? {} : { message }),
  }
}

function requireSessionSummary(value: unknown): SessionSummary {
  if (!isRecord(value)) throw new TypeError('session must be an object.')
  return {
    id: requireNonEmptyString(value.id, 'session.id'),
    title: requireNonEmptyString(value.title, 'session.title'),
    createdAt: requireNonEmptyString(value.createdAt, 'session.createdAt'),
    updatedAt: requireNonEmptyString(value.updatedAt, 'session.updatedAt'),
  }
}

function requireMessage(value: unknown): SessionSnapshot['messages'][number] {
  if (!isRecord(value)) throw new TypeError('message must be an object.')
  const role = requireString(value.role, 'message.role')
  if (!MESSAGE_ROLES.has(role)) throw new TypeError('message.role is invalid.')
  const status = requireString(value.status, 'message.status')
  if (!MESSAGE_STATUSES.has(status)) throw new TypeError('message.status is invalid.')
  const error = value.error
  if (error !== undefined && !isRecord(error)) throw new TypeError('message.error is invalid.')
  return {
    id: requireNonEmptyString(value.id, 'message.id'),
    role: role as SessionSnapshot['messages'][number]['role'],
    content: requireString(value.content, 'message.content'),
    createdAt: requireNonEmptyString(value.createdAt, 'message.createdAt'),
    status: status as SessionSnapshot['messages'][number]['status'],
    ...(error === undefined
      ? {}
      : {
          error: {
            code: requireString(error.code, 'message.error.code'),
            message: requireString(error.message, 'message.error.message'),
          },
        }),
  }
}

function requireSnapshot(value: unknown): SessionSnapshot {
  if (!isRecord(value) || !Array.isArray(value.messages)) {
    throw new TypeError('session snapshot must be an object.')
  }
  return {
    session: requireSessionSummary(value.session),
    messages: value.messages.map(requireMessage),
  }
}

function requirePromptEvent(value: unknown): PromptEvent {
  if (!isRecord(value)) throw new TypeError('prompt event must be an object.')
  const type = requireString(value.type, 'event.type')
  const requestId = requireNonEmptyString(value.requestId, 'event.requestId')
  switch (type) {
    case 'delta':
      return { type, requestId, content: requireString(value.content, 'event.content') }
    case 'start':
    case 'done':
      return { type, requestId, sessionId: requireNonEmptyString(value.sessionId, 'event.sessionId') }
    case 'error':
      return {
        type,
        requestId,
        sessionId: requireNonEmptyString(value.sessionId, 'event.sessionId'),
        code: requireString(value.code, 'event.code'),
        message: requireString(value.message, 'event.message'),
      }
    default:
      throw new TypeError(`Unknown prompt event type: ${type}`)
  }
}

function requirePromptSubmission(value: unknown): PromptSubmission {
  if (!isRecord(value)) throw new TypeError('prompt must be an object.')
  return {
    sessionId: requireNonEmptyString(value.sessionId, 'prompt.sessionId'),
    text: requireNonEmptyString(value.text, 'prompt.text'),
  }
}

function requireModelCatalog(value: unknown): ModelCatalog {
  if (!isRecord(value) || !Array.isArray(value.providers)) {
    throw new TypeError('model catalog must be an object.')
  }
  return {
    providers: value.providers.map((entry, index) => {
      if (!isRecord(entry) || !Array.isArray(entry.models)) {
        throw new TypeError(`model catalog provider ${index} is invalid.`)
      }
      return {
        slug: requireNonEmptyString(entry.slug, `model catalog provider ${index}.slug`),
        name: requireString(entry.name, `model catalog provider ${index}.name`),
        models: entry.models.map((model) => requireNonEmptyString(model, 'model id')),
        totalModels: Number(entry.totalModels ?? entry.models.length),
        isCurrent: Boolean(entry.isCurrent),
      }
    }),
    currentModel: requireString(value.currentModel ?? '', 'model catalog.currentModel'),
    currentProvider: requireString(
      value.currentProvider ?? '',
      'model catalog.currentProvider',
    ),
  }
}

function toError(error: unknown): Error {
  if (error instanceof Error) return new Error(error.message)
  if (typeof error === 'string') return new Error(error)
  if (isRecord(error) && typeof error.message === 'string') {
    const converted = new Error(error.message)
    if (typeof error.code === 'string') Object.assign(converted, { code: error.code })
    return converted
  }
  return new Error('An unexpected error occurred.')
}

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args)
  } catch (error) {
    throw toError(error)
  }
}

function subscribe<T>(
  event: string,
  handler: (payload: T) => void,
  parse?: (payload: unknown) => T,
): () => void {
  if (typeof handler !== 'function') throw new TypeError('The event handler must be a function.')

  let unlisten: UnlistenFn | null = null
  let disposed = false

  void listen<unknown>(event, (incoming) => {
    try {
      handler(parse ? parse(incoming.payload) : (incoming.payload as T))
    } catch {
      // A malformed event is dropped rather than breaking the renderer.
    }
  })
    .then((stop) => {
      if (disposed) {
        stop()
        return
      }
      unlisten = stop
    })
    .catch(() => undefined)

  return () => {
    disposed = true
    if (unlisten) {
      unlisten()
      unlisten = null
    }
  }
}

const api: IpcApi = {
  getIdentity: async () => requireIdentity(await call('identity_get')),

  getConfig: async () => requireConfig(await call('config_get')),

  saveConfig: async (config: ClientConfig) =>
    requireConfig(await call('config_save', { payload: requireConfig(config) })),

  getConnectionStatus: async () =>
    requireConnectionStatus(await call('connection_status')),

  connect: async () => requireConnectionStatus(await call('connection_connect')),

  disconnect: async () => {
    await call('connection_disconnect')
  },

  listSessions: async () =>
    (await call<unknown[]>('sessions_list')).map((entry) => requireSessionSummary(entry)),

  createSession: async () => requireSessionSummary(await call('sessions_create')),

  activateSession: async (id: string) =>
    requireSnapshot(
      await call('sessions_activate', {
        sessionId: requireNonEmptyString(id, 'session id'),
      }),
    ),

  getSession: async (id: string) =>
    requireSnapshot(
      await call('sessions_get', {
        sessionId: requireNonEmptyString(id, 'session id'),
      }),
    ),

  sendPrompt: async (input: PromptSubmission) =>
    (await call<unknown>('prompt_send', { payload: requirePromptSubmission(input) })) as {
      requestId: string
    },

  modelsCatalog: async (sessionId: string) =>
    requireModelCatalog(
      await call('models_catalog', {
        sessionId: requireNonEmptyString(sessionId, 'session id'),
      }),
    ),

  selectModel: async (sessionId: string, model: string, provider: string) =>
    requireString(
      await call('model_select', {
        sessionId: requireNonEmptyString(sessionId, 'session id'),
        model: requireNonEmptyString(model, 'model id'),
        provider: requireNonEmptyString(provider, 'provider slug'),
      }),
      'model switch reply',
    ),

  onPromptEvent: (handler) => subscribe(EVENTS.promptEvent, handler, requirePromptEvent),

  onConnectionStatus: (handler) =>
    subscribe(EVENTS.connectionStatusChanged, handler, requireConnectionStatus),

  onHistoryChanged: (handler) => subscribe(EVENTS.historyChanged, handler),
}

export const bridge: IpcApi = Object.freeze(api)
