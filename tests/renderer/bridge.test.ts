import { describe, expect, it, vi } from 'vitest'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { bridge } from '@renderer/bridge'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
}))

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(),
}))

const DOCUMENTED_MEMBERS = [
  'activateSession',
  'connect',
  'createSession',
  'disconnect',
  'getConfig',
  'getConnectionStatus',
  'getIdentity',
  'getSession',
  'listSessions',
  'modelsCatalog',
  'onConnectionStatus',
  'onHistoryChanged',
  'onPromptEvent',
  'saveConfig',
  'selectModel',
  'sendPrompt',
].sort()

describe('typed bridge', () => {
  it('exposes exactly the frozen members', () => {
    expect(Object.keys(bridge).sort()).toEqual(DOCUMENTED_MEMBERS)
  })

  it('maps commands to the registered names', async () => {
    vi.mocked(invoke).mockResolvedValue({ address: '200::1', publicKey: 'ab' })
    await expect(bridge.getIdentity()).resolves.toEqual({ address: '200::1', publicKey: 'ab' })
    expect(invoke).toHaveBeenCalledWith('identity_get', undefined)

    vi.mocked(invoke).mockResolvedValue({ ticket: null })
    await expect(bridge.getConfig()).resolves.toEqual({ ticket: null })
    expect(invoke).toHaveBeenCalledWith('config_get', undefined)

    await bridge.saveConfig({ ticket: null })
    expect(invoke).toHaveBeenCalledWith('config_save', { payload: { ticket: null } })
  })

  it('rejects a malformed config before invoking the backend', async () => {
    vi.mocked(invoke).mockClear()
    await expect(bridge.saveConfig({ ticket: 42 } as never)).rejects.toThrow('string or null')
    expect(invoke).not.toHaveBeenCalled()
  })

  it('validates prompt submissions', async () => {
    vi.mocked(invoke).mockResolvedValue({ requestId: 'r1' })
    await bridge.sendPrompt({ sessionId: 's1', text: 'hello' })
    expect(invoke).toHaveBeenCalledWith('prompt_send', {
      payload: { sessionId: 's1', text: 'hello' },
    })
    await expect(bridge.sendPrompt({ sessionId: '', text: 'hello' })).rejects.toThrow()
    await expect(bridge.sendPrompt({ sessionId: 's1', text: '' })).rejects.toThrow()
  })

  it('validates model catalogs and selection', async () => {
    vi.mocked(invoke).mockResolvedValue({
      providers: [
        { slug: 'openai', name: 'OpenAI', models: ['gpt-5.1'], totalModels: 1, isCurrent: true },
      ],
      currentModel: 'gpt-5.1',
      currentProvider: 'openai',
    })
    await expect(bridge.modelsCatalog('s1')).resolves.toMatchObject({
      currentModel: 'gpt-5.1',
    })
    expect(invoke).toHaveBeenCalledWith('models_catalog', { sessionId: 's1' })

    vi.mocked(invoke).mockResolvedValue('Model changed')
    await expect(bridge.selectModel('s1', 'gpt-5.1', 'openai')).resolves.toBe('Model changed')
    expect(invoke).toHaveBeenCalledWith('model_select', {
      sessionId: 's1',
      model: 'gpt-5.1',
      provider: 'openai',
    })
  })

  it('subscribes to the documented event channels', async () => {
    vi.mocked(listen).mockResolvedValue(() => undefined)
    const stop = bridge.onConnectionStatus(() => undefined)
    expect(listen).toHaveBeenCalledWith('connection:status-changed', expect.any(Function))
    stop()

    bridge.onPromptEvent(() => undefined)
    expect(listen).toHaveBeenCalledWith('prompt:event', expect.any(Function))
    bridge.onHistoryChanged(() => undefined)
    expect(listen).toHaveBeenCalledWith('history:changed', expect.any(Function))
  })
})
