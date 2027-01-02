import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

const root = resolve(import.meta.dirname, '..', '..')
const read = (path) => readFileSync(resolve(root, path), 'utf8')

describe('CI workflows', () => {
  it('verify runs the full CI order in a container-compatible job', () => {
    const verify = read('.github/workflows/verify.yml')
    const order = ['tauri:check', 'typecheck', 'npm test', 'cargo test', 'clippy', 'fmt']
    let cursor = 0
    for (const step of order) {
      const index = verify.indexOf(step, cursor)
      expect(index, `missing or out-of-order step ${step}`).toBeGreaterThanOrEqual(cursor)
      cursor = index
    }
    expect(verify).toContain('scripts/toolchain.mjs node')
  })

  it('release runs on main and v* tags, skips existing releases, and checks tags', () => {
    const release = read('.github/workflows/release.yml')
    expect(release).toContain('branches: [main]')
    expect(release).toContain('tags:')
    expect(release).toContain('v*')
    expect(release).toContain('tag')
    expect(release).toContain('package.json')
    expect(release).toContain('gh release view "$tag"')
    expect(release).toContain('refs/tags/$tag')
    expect(release).toContain('should_release=false')
    expect(release).toContain('--target "$GITHUB_SHA"')
    expect(release).toContain('android:')
    expect(release).toContain('ANDROID_KEYSTORE_BASE64')
    expect(release).toContain('Require the Android signing material')
    expect(release).toContain('scripts/build-android-aar.sh')
    expect(release).toContain('npx tauri android build --apk --target aarch64')
    expect(release).toContain('apksigner')
    expect(release).toContain('needs: [check, build, android]')
    expect(release).toContain('TAURI_SIGNING_PRIVATE_KEY')
    expect(release).toContain('updater signing material')
  })

  it('disables the Go linkname check required by the Android AAR dependency', () => {
    expect(read('scripts/build-android-aar.sh')).toContain('-ldflags=-checklinkname=0')
  })

  it('builds the four supported desktop targets', () => {
    const release = read('.github/workflows/release.yml')
    expect(release).toContain('windows-latest')
    expect(release).toContain('macos-15')
    expect(release).toContain('ubuntu-24.04')
    expect(release).toContain('ubuntu-24.04-arm')
    expect(release).toContain('needs: [check, verify]')
    expect(release).toContain('fail-fast: false')
    expect(release).toContain('Swatinem/rust-cache@v2')
    expect(release).toContain('scripts/fetch-yggstack.mjs')
    expect(release).toContain('verify-release-assets.mjs')
  })
})
