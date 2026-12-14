import {
  MAX_ATTACHMENT_COUNT,
  MAX_TOTAL_ATTACHMENT_BYTES,
  fileIdentity,
  fileToAttachment,
  isValidAttachmentCount,
  isValidTotalAttachmentSize,
  type PendingAttachment,
} from 'hermes-app-common'

export const ATTACHMENT_COUNT_ERROR = `You can attach at most ${MAX_ATTACHMENT_COUNT} files.`
export const ATTACHMENT_TOTAL_ERROR = `Attachments exceed the ${
  MAX_TOTAL_ATTACHMENT_BYTES / (1024 * 1024)
} MiB total limit.`
export const ATTACHMENT_READ_ERROR = 'Attachment could not be read.'

export interface AddAttachmentsOptions {
  /** The current attachments; re-read after every async file read. */
  current(): PendingAttachment[]
  onChange(next: PendingAttachment[]): void
  files: File[]
  /** True once the draft was submitted or reset while a file was still reading. */
  isStale(): boolean
  read?(file: File): Promise<PendingAttachment>
}

/**
 * Reads the files one at a time, dropping duplicates by source key and stopping
 * at the count limit, the total-size limit, or a stale draft. Returns the last
 * error to show, if any. Extracted from the component so the rules are testable.
 */
export async function addAttachments(options: AddAttachmentsOptions): Promise<string | null> {
  const read = options.read ?? fileToAttachment
  let error: string | null = null

  for (const file of options.files) {
    if (options.isStale()) return error
    const key = fileIdentity(file)
    if (options.current().some((attachment) => attachment.sourceKey === key)) continue
    if (!isValidAttachmentCount(options.current().length + 1)) {
      error = ATTACHMENT_COUNT_ERROR
      break
    }

    try {
      const attachment = await read(file)
      // Re-read after the async read so a removal or another addition is respected.
      const latest = options.current()
      if (options.isStale()) return error
      if (!isValidAttachmentCount(latest.length + 1)) {
        error = ATTACHMENT_COUNT_ERROR
        break
      }
      const total = latest.reduce((sum, item) => sum + item.size, 0) + attachment.size
      if (!isValidTotalAttachmentSize(total)) {
        error = ATTACHMENT_TOTAL_ERROR
        continue
      }
      options.onChange([...latest, { ...attachment, sourceKey: key }])
    } catch (cause) {
      error = cause instanceof Error ? cause.message : ATTACHMENT_READ_ERROR
    }
  }

  return error
}

/** Restores the submitted draft unless a newer edit already replaced it. */
export function draftAfterFailedSend(currentDraft: string, sent: string): string {
  return currentDraft.length > 0 ? currentDraft : sent
}

/** Restores the sent attachments unless the user already added new ones. */
export function attachmentsAfterFailedSend(
  current: PendingAttachment[],
  sent: PendingAttachment[],
): PendingAttachment[] {
  return current.length === 0 ? sent : current
}

/** Runs attachment work in order, so two reads that start together cannot race. */
export class AttachmentQueue {
  private tail: Promise<unknown> = Promise.resolve()

  run<T>(task: () => Promise<T>): Promise<T> {
    const next = this.tail.then(task, task)
    this.tail = next.catch(() => undefined)
    return next
  }
}
