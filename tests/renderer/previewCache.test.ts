import { describe, expect, it } from 'vitest'
import { BoundedPreviewCache, PREVIEW_CACHE_LIMIT_BYTES } from '@renderer/previewCache'

function bytes(count: number): string {
  return 'x'.repeat(count)
}

describe('BoundedPreviewCache', () => {
  it('evicts the oldest entry when the byte bound is exceeded', () => {
    const cache = new BoundedPreviewCache()
    const half = PREVIEW_CACHE_LIMIT_BYTES / 2

    cache.set('a', bytes(half))
    cache.set('b', bytes(half))
    expect(cache.size).toBe(2)

    cache.set('c', bytes(half))

    expect(cache.get('a')).toBeUndefined()
    expect(cache.get('b')).toBeDefined()
    expect(cache.get('c')).toBeDefined()
  })

  it('keeps recency on read and refuses one oversized value', () => {
    const cache = new BoundedPreviewCache()
    const half = PREVIEW_CACHE_LIMIT_BYTES / 2
    cache.set('a', bytes(half))
    cache.set('b', bytes(half))

    // Reading `a` makes `b` the oldest entry.
    expect(cache.get('a')).toBeDefined()
    cache.set('c', bytes(half))

    expect(cache.get('a')).toBeDefined()
    expect(cache.get('b')).toBeUndefined()

    const oversized = new BoundedPreviewCache()
    oversized.set('huge', bytes(PREVIEW_CACHE_LIMIT_BYTES + 1))
    expect(oversized.size).toBe(0)
  })

  it('clears by key prefix and by key', () => {
    const cache = new BoundedPreviewCache()
    cache.set('session-a:one', 'first')
    cache.set('session-a:two', 'second')
    cache.set('session-b:one', 'third')

    cache.clear('session-a:')
    expect(cache.get('session-a:one')).toBeUndefined()
    expect(cache.get('session-a:two')).toBeUndefined()
    expect(cache.get('session-b:one')).toBe('third')

    cache.delete('session-b:one')
    expect(cache.size).toBe(0)
    expect(cache.get('session-b:one')).toBeUndefined()

    cache.set('again', 'value')
    cache.clear()
    expect(cache.size).toBe(0)
  })

  it('replaces a value without double counting its bytes', () => {
    const cache = new BoundedPreviewCache()
    const half = PREVIEW_CACHE_LIMIT_BYTES / 2
    cache.set('a', bytes(half))
    cache.set('b', bytes(half))

    // A rewrite must not push out `a`: `b` keeps the same size.
    cache.set('b', bytes(half))
    expect(cache.get('a')).toBeDefined()
    expect(cache.get('b')).toBeDefined()
    expect(cache.size).toBe(2)
  })
})
