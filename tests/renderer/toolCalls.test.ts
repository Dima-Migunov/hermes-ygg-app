import { describe, expect, it } from 'vitest'
import type { ToolCall } from 'hermes-app-common'
import {
  TRUNCATED_ARGUMENTS_NOTE,
  describeToolCall,
  formatToolArguments,
} from '@renderer/toolCalls'

function call(overrides: Partial<ToolCall> = {}): ToolCall {
  return {
    id: 'call-1',
    name: 'search',
    arguments: { query: 'docs' },
    truncated: false,
    lineIndex: 1,
    ...overrides,
  }
}

describe('formatToolArguments', () => {
  it('shows a single string argument as its complete text', () => {
    expect(formatToolArguments({ query: 'find the install guide' })).toBe(
      'find the install guide',
    )
  })

  it('labels multiple arguments and pretty-prints nested values', () => {
    const formatted = formatToolArguments({
      query: 'docs',
      filter: { kind: 'page', tags: ['guide', 'api'] },
      limit: 5,
      exact: true,
    })

    expect(formatted).toContain('query: docs')
    expect(formatted).toContain('limit: 5')
    expect(formatted).toContain('exact: true')
    expect(formatted).toContain('filter: {')
    expect(formatted).toContain('"kind": "page"')
    expect(formatted).toContain('"tags": [')
  })

  it('keeps redaction markers literal', () => {
    const formatted = formatToolArguments({
      token: '[redacted]',
      body: '[omitted]',
    })

    expect(formatted).toContain('token: [redacted]')
    expect(formatted).toContain('body: [omitted]')
  })

  it('never serializes a single string argument as JSON', () => {
    expect(formatToolArguments({ body: '<b>literal</b>' })).toBe('<b>literal</b>')
  })
})

describe('describeToolCall', () => {
  it('includes the tool name and complete arguments', () => {
    const description = describeToolCall(call({ arguments: { query: 'find the docs' } }))

    expect(description).toContain('search')
    expect(description).toContain('find the docs')
  })

  it('adds the truncation note only when the server marked the call', () => {
    expect(describeToolCall(call({ truncated: true }))).toContain(
      TRUNCATED_ARGUMENTS_NOTE,
    )
    expect(describeToolCall(call())).not.toContain(TRUNCATED_ARGUMENTS_NOTE)
  })
})
