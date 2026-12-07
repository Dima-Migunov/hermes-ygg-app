import { describe, expect, it } from 'vitest'
import {
  destinationFor,
  manifest,
  targetFor,
  verifyDigest,
} from '../../scripts/fetch-yggstack.mjs'

describe('yggstack pin', () => {
  it('pins the newest known release for four desktop targets', () => {
    expect(manifest.version).toMatch(/^\d+\.\d+\.\d+$/)
    expect(Object.keys(manifest.assets).sort()).toEqual([
      'aarch64-apple-darwin',
      'aarch64-unknown-linux-gnu',
      'x86_64-pc-windows-msvc',
      'x86_64-unknown-linux-gnu',
    ])
    for (const asset of Object.values(manifest.assets)) {
      expect(asset.sha256).toMatch(/^[0-9a-f]{64}$/)
      expect(asset.file.length).toBeGreaterThan(0)
    }
  })

  it('maps host platforms to target triples', () => {
    expect(targetFor('linux', 'x64')).toBe('x86_64-unknown-linux-gnu')
    expect(targetFor('linux', 'arm64')).toBe('aarch64-unknown-linux-gnu')
    expect(targetFor('darwin', 'arm64')).toBe('aarch64-apple-darwin')
    expect(targetFor('win32', 'x64')).toBe('x86_64-pc-windows-msvc')
    expect(() => targetFor('darwin', 'x64')).toThrow('No pinned')
  })

  it('names the Tauri external binary after the target triple', () => {
    expect(destinationFor('x86_64-unknown-linux-gnu')).toMatch(
      /src-tauri[\\/]binaries[\\/]yggstack-x86_64-unknown-linux-gnu$/,
    )
    expect(destinationFor('x86_64-pc-windows-msvc')).toMatch(/yggstack-x86_64-pc-windows-msvc\.exe$/)
  })

  it('accepts a matching digest and rejects a mismatch', () => {
    const bytes = Buffer.from('pinned sidecar')
    const expected = 'f3c1a64b04a04e4f1e7f3d54c6d8a1be9f7a1e8a2e3f8b7c6d5e4f3a2b1c0d9e'
    expect(() => verifyDigest(bytes, expected)).toThrow('checksum mismatch')
    const actual = require('node:crypto').createHash('sha256').update(bytes).digest('hex')
    expect(verifyDigest(bytes, actual)).toBe(actual)
  })
})
