import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { ModelCatalog } from '@shared/protocol'
import { ModelPicker } from '@renderer/components/ModelPicker'

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true })

let root: Root | null = null
let container: HTMLDivElement | null = null

afterEach(() => {
  act(() => root?.unmount())
  container?.remove()
  root = null
  container = null
})

const catalog: ModelCatalog = {
  providers: [
    {
      slug: 'openai',
      name: 'OpenAI',
      models: ['gpt-5.1', 'gpt-5.1-mini'],
      totalModels: 2,
      isCurrent: true,
    },
    {
      slug: 'anthropic',
      name: 'Anthropic',
      models: ['claude-sonnet'],
      totalModels: 1,
      isCurrent: false,
    },
  ],
  currentModel: 'gpt-5.1',
  currentProvider: 'openai',
}

function render(element: React.ReactElement): HTMLDivElement {
  container = document.createElement('div')
  document.body.append(container)
  root = createRoot(container)
  act(() => root?.render(element))
  return container
}

describe('model picker', () => {
  it('lists providers and selects a model', () => {
    const onSelect = vi.fn()
    const element = render(
      <ModelPicker
        open
        catalog={catalog}
        loading={false}
        selecting={false}
        error={null}
        onClose={vi.fn()}
        onSelect={onSelect}
      />,
    )
    expect(element.textContent).toContain('OpenAI')
    expect(element.textContent).toContain('claude-sonnet')
    expect(element.textContent).toContain('selected')

    const row = Array.from(element.querySelectorAll<HTMLButtonElement>('.model-row')).find(
      (button) => button.textContent?.includes('claude-sonnet'),
    )
    act(() => row?.click())
    expect(onSelect).toHaveBeenCalledWith('claude-sonnet', 'anthropic')
  })

  it('filters models by the search query', () => {
    const element = render(
      <ModelPicker
        open
        catalog={catalog}
        loading={false}
        selecting={false}
        error={null}
        onClose={vi.fn()}
        onSelect={vi.fn()}
      />,
    )
    const search = element.querySelector('input[type="search"]') as HTMLInputElement
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set
    act(() => {
      setter?.call(search, 'claude')
      search.dispatchEvent(new Event('input', { bubbles: true }))
    })
    expect(element.textContent).toContain('claude-sonnet')
    expect(element.textContent).not.toContain('gpt-5.1-mini')
  })

  it('shows errors and the empty catalog state', () => {
    const element = render(
      <ModelPicker
        open
        catalog={null}
        loading={false}
        selecting={false}
        error="The server does not support model selection."
        onClose={vi.fn()}
        onSelect={vi.fn()}
      />,
    )
    expect(element.textContent).toContain('does not support model selection')
  })
})
