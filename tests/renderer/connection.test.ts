import { describe, expect, it } from 'vitest'
import type { ConnectionState } from 'hermes-app-common'
import { connectionLabel } from 'hermes-app-common'
import { formatWindowTitle } from '@renderer/connection'

describe('formatWindowTitle', () => {
  const version = '1.2.3'
  it.each([
    ['disconnected', `Hermes Ygg: ${version} - Disconnected`],
    ['connecting', `Hermes Ygg: ${version} - Connecting…`],
    ['connected', `Hermes Ygg: ${version} - Connected`],
    ['error', `Hermes Ygg: ${version} - Error`],
  ] as const)('formats the %s state', (state, expected) => {
    expect(formatWindowTitle(state as ConnectionState, version)).toBe(expected)
  })

  it('labels every connection state', () => {
    for (const state of ['disconnected', 'connecting', 'connected', 'error'] as const) {
      expect(connectionLabel(state)).toBeTruthy()
    }
  })
})
