import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import { nodeVersion } from '../../scripts/toolchain.mjs'

const root = resolve(import.meta.dirname, '..', '..')
const read = (path) => readFileSync(resolve(root, path), 'utf8')

describe('toolchain pins', () => {
  it('keeps .nvmrc, package engines, and the container in sync', () => {
    const node = nodeVersion()
    expect(JSON.parse(read('package.json')).engines.node).toBe(`>=${node}`)
    expect(read('container/Dockerfile')).toContain(`ARG NODE_VERSION=${node}`)
    expect(node).toMatch(/^\d+\.\d+\.\d+$/)
  })

  it('keeps the version manifests in sync', () => {
    const version = JSON.parse(read('package.json')).version
    expect(JSON.parse(read('src-tauri/tauri.conf.json')).version).toBe(version)
    expect(read('src-tauri/Cargo.toml')).toMatch(
      new RegExp(`\\[package\\][\\s\\S]*?version = "${version.replace(/\./g, '\\.')}"`),
    )
  })
})
