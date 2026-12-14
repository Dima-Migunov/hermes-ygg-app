import type { ToolCall } from 'hermes-app-common'

export const TRUNCATED_ARGUMENTS_NOTE = 'The server truncated these arguments.'

function formatValue(value: unknown): string {
  if (typeof value === 'string') return value
  if (typeof value === 'number' || typeof value === 'boolean') return String(value)
  if (value === null) return 'null'
  try {
    return JSON.stringify(value, null, 2) ?? String(value)
  } catch {
    return String(value)
  }
}

/**
 * A single string argument (such as a search query) is shown as its complete
 * text. Everything else is labelled per key, with nested values pretty-printed.
 */
export function formatToolArguments(argumentsValue: Record<string, unknown>): string {
  const entries = Object.entries(argumentsValue)
  if (entries.length === 1 && typeof entries[0]?.[1] === 'string') {
    return entries[0][1]
  }
  return entries.map(([key, value]) => `${key}: ${formatValue(value)}`).join('\n')
}

export function describeToolCall(call: ToolCall): string {
  const description = `${call.name}\n${formatToolArguments(call.arguments)}`
  return call.truncated ? `${description}\n${TRUNCATED_ARGUMENTS_NOTE}` : description
}
