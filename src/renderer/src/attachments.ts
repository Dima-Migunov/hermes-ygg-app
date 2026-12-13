import type { AttachmentKind, AttachmentPayload } from '@shared/protocol'

export const MAX_ATTACHMENT_COUNT = 10
export const MAX_ATTACHMENT_BYTES = 10 * 1024 * 1024
export const MAX_TOTAL_ATTACHMENT_BYTES = 25 * 1024 * 1024
export const MAX_ATTACHMENT_ID_LENGTH = 64
export const MAX_ATTACHMENT_NAME_LENGTH = 255
export const MAX_ATTACHMENT_MIME_LENGTH = 255

export function isValidAttachmentCount(count: number): boolean {
  return Number.isInteger(count) && count >= 0 && count <= MAX_ATTACHMENT_COUNT
}

export function isValidAttachmentSize(size: number): boolean {
  return Number.isSafeInteger(size) && size > 0 && size <= MAX_ATTACHMENT_BYTES
}

export function isValidTotalAttachmentSize(total: number): boolean {
  return Number.isSafeInteger(total) && total >= 0 && total <= MAX_TOTAL_ATTACHMENT_BYTES
}

export type AttachmentRejection = 'count' | 'total' | 'duplicate'

/**
 * The one attachment ladder: unique ids, at most `MAX_ATTACHMENT_COUNT`
 * entries, and a bounded total size. Callers either reject the whole payload
 * (the IPC bridge) or skip the entry (stored/runtime history), so the rules
 * live here once.
 */
export function createAttachmentLadder(): {
  accept(id: string, size: number): AttachmentRejection | null
  readonly size: number
  readonly totalSize: number
} {
  const ids = new Set<string>()
  let total = 0
  return {
    accept(id: string, size: number): AttachmentRejection | null {
      if (ids.has(id)) return 'duplicate'
      if (!isValidAttachmentCount(ids.size + 1)) return 'count'
      const nextTotal = total + size
      if (!isValidTotalAttachmentSize(nextTotal)) return 'total'
      ids.add(id)
      total = nextTotal
      return null
    },
    get size(): number {
      return ids.size
    },
    get totalSize(): number {
      return total
    },
  }
}

// Compiled once: the rule is applied inside loops over files and attachments.
const ATTACHMENT_ID_PATTERN = new RegExp(`^[A-Za-z0-9_-]{1,${MAX_ATTACHMENT_ID_LENGTH}}$`)

export function isValidAttachmentId(id: string): boolean {
  return ATTACHMENT_ID_PATTERN.test(id)
}

export function isSafeAttachmentName(name: string): boolean {
  return (
    name.length > 0 &&
    name !== '.' &&
    name !== '..' &&
    [...name].length <= MAX_ATTACHMENT_NAME_LENGTH &&
    !/[/\\\u0000-\u001f\u007f-\u009f]/.test(name)
  )
}

export function isValidAttachmentMime(mime: string): boolean {
  return mime.length > 0 && [...mime].length <= MAX_ATTACHMENT_MIME_LENGTH
}

export function formatAttachmentSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 * 1024) {
    const kib = bytes / 1024
    return `${kib < 10 ? kib.toFixed(1) : Math.round(kib)} KiB`
  }
  if (bytes < 1024 * 1024 * 1024) {
    const mib = bytes / (1024 * 1024)
    return `${mib < 10 ? mib.toFixed(1) : Math.round(mib)} MiB`
  }
  const gib = bytes / (1024 * 1024 * 1024)
  return `${gib < 10 ? gib.toFixed(1) : Math.round(gib)} GiB`
}

export interface PendingAttachment extends AttachmentPayload {
  previewUrl?: string
  /** Local identity used to ignore the same file added twice. */
  sourceKey?: string
}

/** Stable identity for one local file, including duplicates from two clipboard lists. */
export function fileIdentity(file: File): string {
  return `${file.name}:${file.size}:${file.lastModified}:${file.type}`
}

const IMAGE_MIME_TYPES = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp'])

export async function fileToAttachment(file: File): Promise<PendingAttachment> {
  if (!isValidAttachmentSize(file.size)) {
    throw new Error(
      file.size === 0 ? 'Attachment is empty.' : 'Attachment exceeds the 10 MiB limit.',
    )
  }

  const mime = isValidAttachmentMime(file.type) ? file.type : 'application/octet-stream'
  const kind: AttachmentKind = IMAGE_MIME_TYPES.has(mime.toLowerCase()) ? 'image' : 'file'
  const previewUrl = await readAsDataUrl(file)

  return {
    id: crypto.randomUUID(),
    kind,
    name: isSafeAttachmentName(file.name) ? file.name : kind,
    mime,
    size: file.size,
    data: previewUrl.slice(previewUrl.indexOf(',') + 1),
    ...(kind === 'image' ? { previewUrl } : {}),
  }
}

function readAsDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => {
      if (typeof reader.result === 'string') resolve(reader.result)
      else reject(new Error('Attachment could not be read.'))
    }
    reader.onerror = () => reject(new Error('Attachment could not be read.'))
    reader.readAsDataURL(file)
  })
}
