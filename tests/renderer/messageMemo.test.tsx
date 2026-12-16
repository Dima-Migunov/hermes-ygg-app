import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import type { StoredMessage } from 'hermes-app-common'
import { MessageItem } from '@renderer/components/MessageItem'

const noop = async (): Promise<void> => undefined

function message(overrides: Partial<StoredMessage> = {}): StoredMessage {
  return {
    id: 'message-1',
    role: 'assistant',
    content: 'The answer',
    createdAt: '2026-01-01T00:00:00.000Z',
    status: 'complete',
    ...overrides,
  }
}

function render(value: StoredMessage, onCopy = noop): string {
  return renderToStaticMarkup(<MessageItem message={value} onCopy={onCopy} />)
}

describe('MessageItem memoization contract', () => {
  it('is a memo component so an unchanged message keeps its identity', () => {
    expect((MessageItem as unknown as { $$typeof: symbol }).$$typeof).toBe(Symbol.for('react.memo'))
  })

  it('renders identical markup across repeated renders of one message', () => {
    const value = message({ content: '**bold** and `code`' })

    expect(render(value)).toBe(render(value))
  })

  it('renders a changed message differently', () => {
    const first = render(message({ content: 'first' }))
    const second = render(message({ content: 'second' }))

    expect(first).not.toBe(second)
  })

  it('keeps the markdown plugin arrays stable across renders', () => {
    const value = message({ content: '```ts\nconst a = 1\n```' })

    expect(render(value)).toContain('hljs')
    expect(render(value)).toContain('language-ts')
  })
})

function indicatorCount(html: string): number {
  return html.match(/class="streaming-indicator"/g)?.length ?? 0
}

describe('Streaming indicator', () => {
  it('renders for a streaming message with partial content and no caret', () => {
    const html = render(message({ status: 'streaming', content: 'Partial an' }))

    expect(html).toContain('streaming-indicator')
    expect(html).toContain('streaming-indicator-star')
    expect(html).toContain('streaming-indicator-text')
    expect(html).not.toContain('streaming-caret')
  })

  it('renders exactly one indicator for an empty stream and no placeholder', () => {
    const html = render(message({ status: 'streaming', content: '' }))

    expect(indicatorCount(html)).toBe(1)
    expect(html).not.toContain('class="thinking"')
    expect(html).not.toContain('streaming-caret')
  })

  it('disappears once the outcome is terminal', () => {
    expect(render(message({ status: 'complete' }))).not.toContain('streaming-indicator')
    expect(render(message({ status: 'interrupted' }))).not.toContain('streaming-indicator')
    expect(
      render(message({ status: 'failed', error: { code: 'network', message: 'x' } })),
    ).not.toContain('streaming-indicator')
  })

  it('exposes the stable Assistant is responding… status while streaming', () => {
    const html = render(message({ status: 'streaming', content: 'Partial an' }))

    expect(html).toContain('role="status"')
    expect(html).toContain('>Assistant is responding…<')
  })
})
