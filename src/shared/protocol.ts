export type ConnectionState = 'disconnected' | 'connecting' | 'connected' | 'error'

export interface ConnectionStatus {
  state: ConnectionState
  message?: string
}

export interface Identity {
  address: string
  publicKey: string
}

export interface ClientConfig {
  ticket: string | null
}

export type MessageRole = 'user' | 'assistant'

export type MessageStatus = 'complete' | 'streaming' | 'failed' | 'interrupted'

export interface StoredError {
  code: string
  message: string
}

export interface StoredMessage {
  id: string
  role: MessageRole
  content: string
  createdAt: string
  status: MessageStatus
  error?: StoredError
}

export interface SessionSummary {
  id: string
  title: string
  createdAt: string
  updatedAt: string
}

export interface SessionSnapshot {
  session: SessionSummary
  messages: StoredMessage[]
}

export interface ModelProvider {
  slug: string
  name: string
  models: string[]
  totalModels: number
  isCurrent: boolean
}

export interface ModelCatalog {
  providers: ModelProvider[]
  currentModel: string
  currentProvider: string
}

export type PromptEvent =
  | { type: 'start'; requestId: string; sessionId: string }
  | { type: 'delta'; requestId: string; content: string }
  | { type: 'done'; requestId: string; sessionId: string }
  | { type: 'error'; requestId: string; sessionId: string; code: string; message: string }

export interface PromptSubmissionResult {
  requestId: string
}

export interface AppError {
  code: string
  message: string
}
