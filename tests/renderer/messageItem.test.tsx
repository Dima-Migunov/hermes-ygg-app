import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it } from 'vitest'
import { MessageItem } from '@renderer/components/MessageItem'

describe('message rendering', () => {
  it('renders tool progress as ordinary assistant text', () => {
    const html = renderToStaticMarkup(
      <MessageItem
        message={{
          id: 'm1',
          role: 'assistant',
          content: 'Searching the web…\n\nFound **two** results.',
          createdAt: '2026-01-01T00:00:00.000Z',
          status: 'complete',
        }}
      />,
    )
    expect(html).toContain('Searching the web')
    expect(html).toContain('<strong>two</strong>')
    expect(html).not.toContain('tool-call')
    expect(html).not.toContain('data-tool')
  })

  it('renders streamed markdown safely', () => {
    const html = renderToStaticMarkup(
      <MessageItem
        message={{
          id: 'm2',
          role: 'assistant',
          content: '<script>alert(1)</script>\n\n- one\n- two',
          createdAt: '2026-01-01T00:00:00.000Z',
          status: 'streaming',
        }}
      />,
    )
    expect(html).not.toContain('<script>')
    expect(html).toContain('<li>one</li>')
    expect(html).toContain('streaming')
  })

  it('shows the failure message without discarding partial text', () => {
    const html = renderToStaticMarkup(
      <MessageItem
        message={{
          id: 'm3',
          role: 'assistant',
          content: 'partial answer',
          createdAt: '2026-01-01T00:00:00.000Z',
          status: 'failed',
          error: { code: 'timeout', message: 'The turn timed out.' },
        }}
      />,
    )
    expect(html).toContain('partial answer')
    expect(html).toContain('The turn timed out.')
  })
})
