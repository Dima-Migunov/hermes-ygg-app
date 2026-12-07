import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Composer } from '@renderer/components/Composer'

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true })

let root: Root | null = null
let container: HTMLDivElement | null = null

function render(element: React.ReactElement): HTMLDivElement {
  container = document.createElement('div')
  document.body.append(container)
  root = createRoot(container)
  act(() => root?.render(element))
  return container
}

afterEach(() => {
  act(() => root?.unmount())
  container?.remove()
  root = null
  container = null
})

function type(element: HTMLTextAreaElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(
    HTMLTextAreaElement.prototype,
    'value',
  )?.set
  act(() => {
    setter?.call(element, value)
    element.dispatchEvent(new Event('input', { bubbles: true }))
  })
}

describe('composer', () => {
  it('is disabled while a turn is in flight', () => {
    const onSend = vi.fn()
    const element = render(
      <Composer
        status={{ state: 'connected' }}
        hasTicket
        inFlight
        onSend={onSend}
      />,
    )
    expect((element.querySelector('textarea') as HTMLTextAreaElement).disabled).toBe(true)
    expect((element.querySelector('.send-button') as HTMLButtonElement).disabled).toBe(true)
    expect(element.textContent).toContain('Hermes is responding')
  })

  it('is disabled without a ticket and explains the next step', () => {
    const element = render(
      <Composer status={{ state: 'disconnected' }} hasTicket={false} inFlight={false} onSend={vi.fn()} />,
    )
    expect((element.querySelector('textarea') as HTMLTextAreaElement).disabled).toBe(true)
    expect(element.textContent).toContain('Save a server ticket')
  })

  it('sends only the prompt text', () => {
    const onSend = vi.fn()
    const element = render(
      <Composer status={{ state: 'connected' }} hasTicket inFlight={false} onSend={onSend} />,
    )
    const textarea = element.querySelector('textarea') as HTMLTextAreaElement
    type(textarea, '  hello Yggdrasil  ')
    act(() => {
      ;(element.querySelector('.send-button') as HTMLButtonElement).click()
    })
    expect(onSend).toHaveBeenCalledWith('  hello Yggdrasil  ')
    expect(textarea.value).toBe('')
  })
})
