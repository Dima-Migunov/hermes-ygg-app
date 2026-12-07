import type {
  ClientConfig,
  ConnectionStatus,
  Identity,
  ModelCatalog,
  PromptEvent,
  PromptSubmissionResult,
  SessionSnapshot,
  SessionSummary,
} from './protocol'

export interface PromptSubmission {
  sessionId: string
  text: string
}

export interface IpcApi {
  getIdentity(): Promise<Identity>
  getConfig(): Promise<ClientConfig>
  saveConfig(config: ClientConfig): Promise<ClientConfig>
  getConnectionStatus(): Promise<ConnectionStatus>
  connect(): Promise<ConnectionStatus>
  disconnect(): Promise<void>
  listSessions(): Promise<SessionSummary[]>
  createSession(): Promise<SessionSummary>
  activateSession(id: string): Promise<SessionSnapshot>
  getSession(id: string): Promise<SessionSnapshot>
  sendPrompt(input: PromptSubmission): Promise<PromptSubmissionResult>
  modelsCatalog(sessionId: string): Promise<ModelCatalog>
  selectModel(sessionId: string, model: string, provider: string): Promise<string>
  onPromptEvent(handler: (event: PromptEvent) => void): () => void
  onConnectionStatus(handler: (status: ConnectionStatus) => void): () => void
  onHistoryChanged(handler: () => void): () => void
}
