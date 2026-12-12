import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

const root = resolve(import.meta.dirname, '..', '..')
const read = (path) => readFileSync(resolve(root, path), 'utf8')

describe('tauri configuration', () => {
  const config = JSON.parse(read('src-tauri/tauri.conf.json'))

  it('uses the Yggdrasil product identity', () => {
    expect(config.productName).toBe('Hermes Ygg App')
    expect(config.identifier).toBe('com.number0.hermes-ygg-app')
    expect(config.version).toBe(JSON.parse(read('package.json')).version)
  })

  it('hardens the webview', () => {
    expect(config.app.withGlobalTauri).toBe(false)
    expect(config.app.security.csp).toContain("default-src 'self'")
    expect(config.app.security.csp).not.toContain('localhost:1420')
    expect(config.app.security.devCsp).toContain('localhost:1420')
    expect(config.app.security.csp).toContain("object-src 'none'")
  })

  it('bundles the sidecar and its notices', () => {
    expect(config.bundle.externalBin).toEqual(['binaries/yggstack'])
    expect(config.bundle.resources).toContain('../sidecar/LICENSE-yggdrasil.txt')
  })

  it('keeps the desktop bundle unchanged and overrides it for Android', () => {
    const text = read('src-tauri/tauri.conf.json')
    expect(text).not.toContain('android')
    expect(config.bundle.targets).toEqual(['deb', 'appimage', 'nsis', 'dmg', 'app'])
    const android = JSON.parse(read('src-tauri/tauri.android.conf.json'))
    expect(android.bundle.externalBin).toEqual([])
  })
})

describe('cargo manifest', () => {
  const cargo = read('src-tauri/Cargo.toml')

  it('depends on the Yggdrasil protocol stack only', () => {
    expect(cargo).toContain('ed25519-dalek')
    expect(cargo).toContain('sha2')
    expect(cargo).not.toMatch(/iroh/)
    expect(cargo).toContain('tauri-plugin-updater')
    expect(cargo).not.toContain('tauri-plugin-android')
  })
})
