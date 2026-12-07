import { useCallback, useEffect, useMemo, useReducer, useState } from 'react'
import type { IpcApi } from '@shared/ipc'
import type {
  ClientConfig,
  ConnectionStatus,
  Identity,
  ModelCatalog,
  SessionSnapshot,
  SessionSummary,
} from '@shared/protocol'
import { bridge } from './bridge'
import { chatReducer, initialChatState } from './state/chatReducer'

export interface ChatController {
  identity: Identity | null
  config: ClientConfig
  status: ConnectionStatus
  sessions: SessionSummary[]
  snapshot: SessionSnapshot | null
  messages: ReturnType<typeof chatReducer>['messages']
  inFlight: boolean
  error: string | null
  fatal: string | null
  loading: boolean
  saveTicket(ticket: string): Promise<string | null>
  connect(): Promise<void>
  disconnect(): Promise<void>
  newChat(): Promise<void>
  selectSession(id: string): Promise<void>
  sendPrompt(text: string): Promise<void>
  modelCatalog: ModelCatalog | null
  modelPickerOpen: boolean
  modelLoading: boolean
  modelSelecting: boolean
  modelError: string | null
  openModelPicker(): Promise<void>
  closeModelPicker(): void
  chooseModel(model: string, provider: string): Promise<void>
}

async function loadMostRecent(api: IpcApi): Promise<SessionSnapshot> {
  let sessions = await api.listSessions()
  if (sessions.length === 0) {
    const created = await api.createSession()
    sessions = [created]
  }
  const first = sessions[0]
  if (!first) throw new Error('No session is available.')
  return api.getSession(first.id)
}

export function useChatController(api: IpcApi = bridge): ChatController {
  const [state, dispatch] = useReducer(chatReducer, initialChatState)
  const [identity, setIdentity] = useState<Identity | null>(null)
  const [config, setConfig] = useState<ClientConfig>({ ticket: null })
  const [status, setStatus] = useState<ConnectionStatus>({ state: 'disconnected' })
  const [sessions, setSessions] = useState<SessionSummary[]>([])
  const [snapshot, setSnapshot] = useState<SessionSnapshot | null>(null)
  const [loading, setLoading] = useState(true)
  const [fatal, setFatal] = useState<string | null>(null)
  const [modelCatalog, setModelCatalog] = useState<ModelCatalog | null>(null)
  const [modelPickerOpen, setModelPickerOpen] = useState(false)
  const [modelLoading, setModelLoading] = useState(false)
  const [modelSelecting, setModelSelecting] = useState(false)
  const [modelError, setModelError] = useState<string | null>(null)

  const refreshSessions = useCallback(async () => {
    const list = await api.listSessions()
    setSessions(list)
  }, [api])

  const reloadActive = useCallback(async () => {
    const list = await api.listSessions()
    setSessions(list)
    const active = list[0]
    if (!active) return
    const next = await api.getSession(active.id)
    setSnapshot(next)
  }, [api])

  useEffect(() => {
    let cancelled = false
    const unlisteners: Array<() => void> = []

    void (async () => {
      try {
        const [loadedIdentity, loadedConfig, loadedStatus, initialSnapshot] = await Promise.all([
          api.getIdentity(),
          api.getConfig(),
          api.getConnectionStatus(),
          loadMostRecent(api),
        ])
        if (cancelled) return
        setIdentity(loadedIdentity)
        setConfig(loadedConfig)
        setStatus(loadedStatus)
        setSnapshot(initialSnapshot)
        dispatch({ type: 'loaded', snapshot: initialSnapshot })
        await refreshSessions()
      } catch (error) {
        if (!cancelled) {
          setFatal(error instanceof Error ? error.message : 'The application could not start.')
        }
      } finally {
        if (!cancelled) setLoading(false)
      }
    })()

    try {
      unlisteners.push(api.onPromptEvent((event) => dispatch({ type: 'event', event })))
      unlisteners.push(api.onConnectionStatus((next) => setStatus(next)))
      unlisteners.push(
        api.onHistoryChanged(() => {
          void refreshSessions().catch(() => undefined)
        }),
      )
    } catch {
      // A missing event bridge keeps the app usable in a plain browser preview.
    }

    return () => {
      cancelled = true
      for (const unlisten of unlisteners) unlisten()
    }
  }, [api, refreshSessions])

  // After a terminal frame the backend has persisted the canonical transcript.
  const settled = state.pending === null && state.messages.some((m) => m.role === 'assistant')
  useEffect(() => {
    if (!settled || fatal) return
    void reloadActive().catch(() => undefined)
    // Runs once per completed turn, not per message mutation.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [state.pending])

  const sendPrompt = useCallback(
    async (text: string) => {
      if (!snapshot || state.pending !== null || !text.trim()) return
      const trimmed = text.trim()
      dispatch({
        type: 'submitted',
        text: trimmed,
        requestId: 'pending',
        createdAt: new Date().toISOString(),
      })
      try {
        await api.sendPrompt({ sessionId: snapshot.session.id, text: trimmed })
      } catch (error) {
        dispatch({
          type: 'submitFailed',
          message: error instanceof Error ? error.message : 'The prompt could not be sent.',
        })
      }
    },
    [api, snapshot, state.pending],
  )

  const saveTicket = useCallback(
    async (ticket: string): Promise<string | null> => {
      try {
        const saved = await api.saveConfig({ ticket: ticket.trim() || null })
        setConfig(saved)
        return null
      } catch (error) {
        return error instanceof Error ? error.message : 'The ticket could not be saved.'
      }
    },
    [api],
  )

  const newChat = useCallback(async () => {
    if (state.pending !== null) return
    await api.createSession()
    await reloadActive()
  }, [api, reloadActive, state.pending])

  const selectSession = useCallback(
    async (id: string) => {
      if (state.pending !== null) return
      const next = await api.activateSession(id)
      setSnapshot(next)
      dispatch({ type: 'loaded', snapshot: next })
    },
    [api, state.pending],
  )

  const connect = useCallback(async () => {
    setStatus(await api.connect())
  }, [api])

  const disconnect = useCallback(async () => {
    await api.disconnect()
    setStatus({ state: 'disconnected' })
  }, [api])

  const openModelPicker = useCallback(async () => {
    if (!snapshot) return
    setModelPickerOpen(true)
    setModelLoading(true)
    setModelError(null)
    try {
      setModelCatalog(await api.modelsCatalog(snapshot.session.id))
    } catch (error) {
      setModelCatalog(null)
      setModelError(
        error instanceof Error ? error.message : 'The model catalog is unavailable.',
      )
    } finally {
      setModelLoading(false)
    }
  }, [api, snapshot])

  const closeModelPicker = useCallback(() => {
    setModelPickerOpen(false)
    setModelError(null)
  }, [])

  const chooseModel = useCallback(
    async (model: string, provider: string) => {
      if (!snapshot || modelSelecting) return
      setModelSelecting(true)
      setModelError(null)
      try {
        await api.selectModel(snapshot.session.id, model, provider)
        setModelCatalog(await api.modelsCatalog(snapshot.session.id))
        setModelPickerOpen(false)
      } catch (error) {
        setModelError(
          error instanceof Error ? error.message : 'The model could not be changed.',
        )
      } finally {
        setModelSelecting(false)
      }
    },
    [api, modelSelecting, snapshot],
  )

  const inFlight = state.pending !== null
  const messages = useMemo(() => state.messages, [state.messages])

  return {
    identity,
    config,
    status,
    sessions,
    snapshot,
    messages,
    inFlight,
    error: state.error,
    fatal,
    loading,
    saveTicket,
    connect,
    disconnect,
    newChat,
    selectSession,
    sendPrompt,
    modelCatalog,
    modelPickerOpen,
    modelLoading,
    modelSelecting,
    modelError,
    openModelPicker,
    closeModelPicker,
    chooseModel,
  }
}
