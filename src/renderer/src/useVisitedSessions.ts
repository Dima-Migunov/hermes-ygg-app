import { useRef } from 'react'
import { MAX_CACHED_TRANSCRIPTS } from './state/chatReducer'

/**
 * Bounds the number of mounted session workspaces (MEM-1): the active session
 * plus the most recently visited ones, so every visited session does not keep a
 * full transcript and its runtime alive for the whole run.
 *
 * `limit` is the number of released-to-storage neighbours kept beside the
 * active session; the result is the active id first, then the recent ones.
 * Ids that no longer exist are dropped, and revisiting a session moves it to
 * the front.
 */
export function useVisitedSessions(
  activeSessionId: string | null,
  existingIds: Iterable<string>,
  limit: number = MAX_CACHED_TRANSCRIPTS,
): string[] {
  const orderRef = useRef<string[]>([])
  const existing = new Set(existingIds)

  const order = orderRef.current.filter((id) => existing.has(id))
  const active = activeSessionId !== null && existing.has(activeSessionId) ? activeSessionId : null
  if (active !== null) {
    const index = order.indexOf(active)
    if (index > 0) order.splice(index, 1)
    if (index !== 0) order.unshift(active)
  }
  orderRef.current = order

  const others = order.filter((id) => id !== active)
  return active === null ? others.slice(0, limit) : [active, ...others.slice(0, limit)]
}
