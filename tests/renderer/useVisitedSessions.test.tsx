import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, describe, expect, it } from 'vitest'
import { useVisitedSessions } from '@renderer/useVisitedSessions'

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true })

let root: Root | null = null
let container: HTMLDivElement | null = null
let activeProp: string | null = null
let existingProp: string[] = []
let limitProp: number | undefined
let retained: string[] = []

function Probe(): null {
  retained = useVisitedSessions(activeProp, existingProp, limitProp)
  return null
}

afterEach(() => {
  act(() => root?.unmount())
  container?.remove()
  root = null
  container = null
  retained = []
})

function render(activeSessionId: string | null, existingIds: string[], limit?: number): string[] {
  activeProp = activeSessionId
  existingProp = existingIds
  limitProp = limit
  if (!root) {
    container = document.createElement('div')
    document.body.append(container)
    root = createRoot(container)
  }
  act(() => {
    root?.render(<Probe />)
  })
  return retained
}

describe('useVisitedSessions', () => {
  it('keeps the active session first, then the recent ones, up to the limit', () => {
    const existing = ['s1', 's2', 's3', 's4', 's5', 's6', 's7']
    let ids: string[] = []
    for (const id of existing) ids = render(id, existing)

    // The limit plus the active session.
    expect(ids).toHaveLength(5)
    expect(ids[0]).toBe('s7')
    expect(new Set(ids).size).toBe(ids.length)
  })

  it('keeps the active session mounted even when it is the oldest visit', () => {
    const existing = ['s1', 's2', 's3', 's4', 's5', 's6']
    render('s1', existing)
    for (const id of existing.slice(1)) render(id, existing)

    const ids = render('s1', existing)
    expect(ids[0]).toBe('s1')
    expect(ids).toHaveLength(5)
  })

  it('drops ids that no longer exist', () => {
    render('s1', ['s1', 's2', 's3'])
    render('s2', ['s1', 's2', 's3'])
    const ids = render('s3', ['s1', 's3'])
    expect(ids).toEqual(['s3', 's1'])
  })

  it('moves a revisited session to the front of the recent list', () => {
    const existing = ['s1', 's2', 's3', 's4']
    render('s1', existing)
    render('s2', existing)
    render('s3', existing)
    expect(render('s4', existing)).toEqual(['s4', 's3', 's2', 's1'])

    // Revisit s1: it becomes the active session, and s4 is the most recent other.
    expect(render('s1', existing)).toEqual(['s1', 's4', 's3', 's2'])
  })

  it('returns nothing when there is no active session', () => {
    expect(render(null, ['s1', 's2'])).toEqual([])
  })
})
