import { describe, expect, expectTypeOf, it } from 'vitest'
import { type PromptEvent, type UiResponseFrame, type ServerFrame, type UiResponseType, type UiToolDisplay, type UiToolMetadata, type UiToolMode } from 'hermes-app-common'
import {
  FILE_UPLOAD_CHUNK_BYTES,
  MANAGED_FILE_LISTING_ENTRY_LIMIT,
  MANAGED_FILE_MAX_BYTES,
  MANAGED_FILE_PATH_MAX_BYTES,
  MANAGED_FILES_FEATURE,
  type ClientConfig,
  type Identity,
} from '@shared/protocol'

describe('shared protocol types', () => {
  it('mirrors the managed-files feature and bounds', () => {
    expect(MANAGED_FILES_FEATURE).toBe('managed-files')
    expect(MANAGED_FILE_PATH_MAX_BYTES).toBe(4096)
    expect(MANAGED_FILE_MAX_BYTES).toBe(100 * 1024 * 1024)
    expect(FILE_UPLOAD_CHUNK_BYTES).toBe(1024 * 1024)
    expect(MANAGED_FILE_LISTING_ENTRY_LIMIT).toBe(1000)
  })

  it('models the Yggdrasil identity and ticket-only configuration', () => {
    expectTypeOf<Identity>().toEqualTypeOf<{ address: string; publicKey: string }>()
    expectTypeOf<ClientConfig>().toEqualTypeOf<{ ticket: string | null }>()
  })

  it('models optional UI tool metadata', () => {
    expectTypeOf<UiToolMode>().toEqualTypeOf<'present' | 'prompt_user' | 'render_spec'>()
    expectTypeOf<UiToolDisplay>().toEqualTypeOf<'inline' | 'standalone'>()
    expectTypeOf<UiToolMetadata>().toEqualTypeOf<{
      mode: UiToolMode
      title?: string
      display?: UiToolDisplay
    }>()

    const ui: UiToolMetadata = { mode: 'prompt_user', title: 'Pick one', display: 'standalone' }
    const tool: ServerFrame = {
      type: 'tool',
      name: 'prompt_user',
      arguments: {},
      mode: ui.mode,
      title: ui.title,
      display: ui.display,
      request_id: 'ui-1',
    }
    expect(tool).toMatchObject({ mode: 'prompt_user', display: 'standalone' })
  })

  it('models tool_wait and tool_result server frames', () => {
    const wait: ServerFrame = {
      type: 'tool_wait',
      request_id: 'ui-1',
      tool_call_id: 'call-1',
      mode: 'prompt_user',
      response_type: 'answer',
    }
    const result: ServerFrame = {
      type: 'tool_result',
      request_id: 'ui-1',
      tool_call_id: 'call-1',
      mode: 'prompt_user',
      result: { value: 'yes' },
    }

    expect(wait.type).toBe('tool_wait')
    expect(result.type).toBe('tool_result')
  })

  it('models a bounded ui_response client frame', () => {
    expectTypeOf<UiResponseType>().toEqualTypeOf<'answer' | 'spec_validation'>()
    expectTypeOf<UiResponseFrame>().toEqualTypeOf<{
      type: 'ui_response'
      request_id: string
      tool_call_id: string
      response_type: UiResponseType
      payload: Record<string, unknown>
    }>()

    const answer: UiResponseFrame = {
      type: 'ui_response',
      request_id: 'req-1',
      tool_call_id: 'call-1',
      response_type: 'answer',
      payload: { value: 'yes' },
    }
    expect(answer.response_type).toBe('answer')
  })

  it('allows a bounded preview on file_ref prompt events', () => {
    const event: PromptEvent = {
      requestId: 'request-1',
      type: 'file_ref',
      sessionId: 'session-a',
      id: 'file-1',
      toolCallId: 'call-1',
      name: 'photo.png',
      mime: 'image/png',
      size: 2048,
      preview: '/9j/AA==',
    }
    expect(event.type).toBe('file_ref')
    if (event.type === 'file_ref') expect(event.preview).toBe('/9j/AA==')

    const legacy: PromptEvent = {
      requestId: 'request-2',
      type: 'file_ref',
      sessionId: 'session-a',
      id: 'file-2',
      toolCallId: 'call-2',
      name: 'report.txt',
      mime: 'text/plain',
      size: 11,
    }
    expect(legacy.type).toBe('file_ref')
    if (legacy.type === 'file_ref') expect(legacy.preview).toBeUndefined()
  })
})
