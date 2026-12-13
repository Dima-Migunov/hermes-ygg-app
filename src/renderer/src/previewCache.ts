/**
 * Byte-bounded LRU for attachment and download previews, kept outside the
 * components so the controller can clear it without importing a component.
 */
const PREVIEW_CACHE_BYTES = 32 * 1024 * 1024

export class BoundedPreviewCache {
  private entries = new Map<string, string>()
  private bytes = 0

  get size(): number {
    return this.entries.size
  }

  get(key: string): string | undefined {
    const value = this.entries.get(key)
    if (value === undefined) return undefined
    // Refresh recency so the oldest entry is the one evicted.
    this.entries.delete(key)
    this.entries.set(key, value)
    return value
  }

  set(key: string, value: string): void {
    if (value.length > PREVIEW_CACHE_BYTES) return
    const existing = this.entries.get(key)
    if (existing !== undefined) {
      this.bytes -= existing.length
      this.entries.delete(key)
    }
    this.entries.set(key, value)
    this.bytes += value.length
    while (this.bytes > PREVIEW_CACHE_BYTES) {
      const oldest = this.entries.entries().next().value
      if (!oldest) break
      this.entries.delete(oldest[0])
      this.bytes -= oldest[1].length
    }
  }

  delete(key: string): void {
    const existing = this.entries.get(key)
    if (existing === undefined) return
    this.entries.delete(key)
    this.bytes -= existing.length
  }

  clear(prefix?: string): void {
    if (prefix === undefined) {
      this.entries.clear()
      this.bytes = 0
      return
    }
    for (const key of [...this.entries.keys()]) {
      if (key.startsWith(prefix)) this.delete(key)
    }
  }
}

export const PREVIEW_CACHE_LIMIT_BYTES = PREVIEW_CACHE_BYTES

export const attachmentPreviewCache = new BoundedPreviewCache()
export const downloadPreviewCache = new BoundedPreviewCache()

export function clearAttachmentPreviewCache(sessionId?: string): void {
  attachmentPreviewCache.clear(sessionId ? `${sessionId}:` : undefined)
}

export function clearDownloadPreviewCache(fileId?: string): void {
  if (fileId) downloadPreviewCache.delete(fileId)
  else downloadPreviewCache.clear()
}
