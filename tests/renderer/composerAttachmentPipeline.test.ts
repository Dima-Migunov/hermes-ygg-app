import { describe, expect, it, vi } from 'vitest'
import type { PendingAttachment } from '@renderer/attachments'
import {
  ATTACHMENT_COUNT_ERROR,
  ATTACHMENT_TOTAL_ERROR,
  AttachmentQueue,
  addAttachments,
  attachmentsAfterFailedSend,
  draftAfterFailedSend,
} from '@renderer/composerAttachments'

function source(name: string, size = 4, lastModified = 1_767_225_600_000): File {
  return new File([new Uint8Array(size)], name, {
    type: 'application/octet-stream',
    lastModified,
  })
}

function attachment(name: string, size = 4): PendingAttachment {
  return {
    id: `id-${name}`,
    kind: 'file',
    name,
    mime: 'application/octet-stream',
    size,
    data: 'AAAA',
    sourceKey: `${name}:${size}:1767225600000:application/octet-stream`,
  }
}

describe('addAttachments', () => {
  it('de-duplicates by source key and appends the rest in order', async () => {
    let current: PendingAttachment[] = [attachment('first.bin')]
    const read = vi.fn(async (file: File) => ({ ...attachment(file.name), id: `read-${file.name}` }))

    const error = await addAttachments({
      files: [source('first.bin'), source('second.bin'), source('second.bin')],
      current: () => current,
      onChange: (next) => {
        current = next
      },
      isStale: () => false,
      read,
    })

    expect(error).toBeNull()
    expect(read).toHaveBeenCalledTimes(1)
    expect(current.map((entry) => entry.name)).toEqual(['first.bin', 'second.bin'])
  })

  it('reports the count limit and keeps the first ten', async () => {
    let current: PendingAttachment[] = Array.from({ length: 10 }, (_value, index) =>
      attachment(`file-${index}.bin`),
    )

    const error = await addAttachments({
      files: [source('eleventh.bin')],
      current: () => current,
      onChange: (next) => {
        current = next
      },
      isStale: () => false,
      read: async (file: File) => attachment(file.name),
    })

    expect(error).toBe(ATTACHMENT_COUNT_ERROR)
    expect(current).toHaveLength(10)
  })

  it('reports the total size limit and keeps the earlier attachments', async () => {
    let current: PendingAttachment[] = [attachment('big.bin', 20 * 1024 * 1024)]

    const error = await addAttachments({
      files: [source('another.bin', 10 * 1024 * 1024)],
      current: () => current,
      onChange: (next) => {
        current = next
      },
      isStale: () => false,
      read: async (file: File) => attachment(file.name, file.size),
    })

    expect(error).toBe(ATTACHMENT_TOTAL_ERROR)
    expect(current.map((entry) => entry.name)).toEqual(['big.bin'])
  })

  it('keeps an error message from the reader and carries on with the next file', async () => {
    let current: PendingAttachment[] = []
    const error = await addAttachments({
      files: [source('bad.bin'), source('good.bin')],
      current: () => current,
      onChange: (next) => {
        current = next
      },
      isStale: () => false,
      read: async (file: File) => {
        if (file.name === 'bad.bin') throw new Error('Attachment is empty.')
        return attachment(file.name)
      },
    })

    expect(error).toBe('Attachment is empty.')
    expect(current.map((entry) => entry.name)).toEqual(['good.bin'])
  })

  it('stops when the draft becomes stale', async () => {
    let stale = false
    let current: PendingAttachment[] = []
    const error = await addAttachments({
      files: [source('first.bin'), source('second.bin')],
      current: () => current,
      onChange: (next) => {
        stale = true
        current = next
      },
      isStale: () => stale,
      read: async (file: File) => attachment(file.name),
    })

    expect(error).toBeNull()
    expect(current.map((entry) => entry.name)).toEqual(['first.bin'])
  })
})

describe('failed-send restore rules', () => {
  it('restores the sent draft unless a newer edit replaced it', () => {
    expect(draftAfterFailedSend('', 'the prompt')).toBe('the prompt')
    expect(draftAfterFailedSend('newer text', 'the prompt')).toBe('newer text')
  })

  it('restores the sent attachments unless the user added new ones', () => {
    const sent = [attachment('sent.bin')]
    expect(attachmentsAfterFailedSend([], sent)).toBe(sent)
    const newer = [attachment('newer.bin')]
    expect(attachmentsAfterFailedSend(newer, sent)).toBe(newer)
  })
})

describe('AttachmentQueue', () => {
  it('runs tasks in order even when one fails', async () => {
    const queue = new AttachmentQueue()
    const order: string[] = []
    const first = queue.run(async () => {
      await Promise.resolve()
      order.push('first')
      throw new Error('boom')
    })
    const second = queue.run(async () => {
      order.push('second')
    })

    await expect(first).rejects.toThrow('boom')
    await second
    expect(order).toEqual(['first', 'second'])
  })
})
