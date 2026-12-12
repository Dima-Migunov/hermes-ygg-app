import { mkdtemp, readFile, rm, writeFile, mkdir } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterEach, describe, expect, it } from 'vitest'
import {
  collectAssets,
  expectedAssetNames,
  publishedName,
  verifyChecksums,
  writeUpdaterManifest,
} from '../../scripts/release-assets.mjs'

const VERSION = '0.1.0'
let directories = []

async function temporary() {
  const directory = await mkdtemp(join(tmpdir(), 'hermes-ygg-release-'))
  directories.push(directory)
  return directory
}

async function fixture() {
  const input = await temporary()
  const output = await temporary()
  const names = [
    'Hermes Ygg App_0.1.0_x64-setup.exe',
    'Hermes Ygg App_0.1.0_x64-setup.exe.sig',
    'Hermes Ygg App_0.1.0_aarch64.dmg',
    'Hermes Ygg App.app.tar.gz',
    'Hermes Ygg App.app.tar.gz.sig',
    'Hermes Ygg App_0.1.0_amd64.AppImage',
    'hermes-ygg-app-0.1.0-linux-x86_64.AppImage.tar.gz',
    'hermes-ygg-app-0.1.0-linux-x86_64.AppImage.tar.gz.sig',
    'Hermes Ygg App_0.1.0_aarch64.AppImage',
    'hermes-ygg-app-0.1.0-linux-arm64.AppImage.tar.gz',
    'hermes-ygg-app-0.1.0-linux-arm64.AppImage.tar.gz.sig',
    'hermes-ygg-app_0.1.0_amd64.deb',
    'hermes-ygg-app_0.1.0_arm64.deb',
    'hermes-ygg-app_0.1.0_arm64.apk',
  ]
  await mkdir(input, { recursive: true })
  for (const name of names) {
    await writeFile(join(input, name), name.endsWith('.sig') ? 'signature' : `contents of ${name}`)
  }
  return { input, output }
}

afterEach(async () => {
  await Promise.all(directories.map((directory) => rm(directory, { recursive: true, force: true })))
  directories = []
})

describe('release assets', () => {
  it('publishes the six installers, updater artifacts, the APK, and notices', () => {
    const names = expectedAssetNames(VERSION)
    expect(names).toHaveLength(18)
    expect(names.filter((name) => name.endsWith('.exe'))).toHaveLength(1)
    expect(names.filter((name) => name.endsWith('.exe.sig'))).toHaveLength(1)
    expect(names.filter((name) => name.endsWith('.dmg'))).toHaveLength(1)
    expect(names.filter((name) => name.endsWith('.AppImage'))).toHaveLength(2)
    expect(names.filter((name) => name.endsWith('.deb'))).toHaveLength(2)
    expect(names).toContain('hermes-ygg-app-0.1.0-android-arm64.apk')
    expect(names).toContain('latest.json')
    expect(names).toContain('SHA256SUMS.txt')
    expect(names).toContain('LICENSE-yggdrasil.txt')
    expect(names).toContain('YGGSTACK-NOTICE.txt')
  })

  it('keeps deterministic names for a version and target', () => {
    expect(publishedName({ kind: 'dmg', version: VERSION, arch: 'arm64' })).toBe(
      'hermes-ygg-app-0.1.0-mac-arm64.dmg',
    )
    expect(publishedName({ kind: 'deb', version: VERSION, arch: 'arm64' })).toBe(
      'hermes-ygg-app-0.1.0-linux-arm64.deb',
    )
    expect(publishedName({ kind: 'apk', version: VERSION, arch: 'arm64' })).toBe(
      'hermes-ygg-app-0.1.0-android-arm64.apk',
    )
    expect(publishedName({ kind: 'json', version: VERSION, arch: 'all' })).toBe('latest.json')
  })

  it('collects, renames, and checksums a complete artifact set', async () => {
    const { input, output } = await fixture()
    const collected = await collectAssets({
      inputDirs: [input],
      outputDir: output,
      version: VERSION,
    })

    expect(collected.sort()).toEqual(expectedAssetNames(VERSION))
    const sums = await readFile(join(output, 'SHA256SUMS.txt'), 'utf8')
    expect(sums).toContain('yggstack-x86_64-unknown-linux-gnu')
    expect(sums).toContain('hermes-ygg-app-0.1.0-linux-arm64.deb')
    expect(sums).toContain('hermes-ygg-app-0.1.0-android-arm64.apk')
    expect(await verifyChecksums(output)).toBe(21)
  })

  it('writes a signed manifest with every desktop target', async () => {
    const { input, output } = await fixture()
    await collectAssets({ inputDirs: [input], outputDir: output, version: VERSION })
    const manifest = JSON.parse(await readFile(join(output, 'latest.json'), 'utf8'))
    expect(Object.keys(manifest.platforms).sort()).toEqual([
      'darwin-aarch64',
      'linux-aarch64',
      'linux-x86_64',
      'windows-x86_64',
    ])
    expect(manifest.platforms['windows-x86_64'].signature).toBe('signature')
    expect(manifest.platforms['linux-x86_64'].url).toContain(
      'hermes-ygg-app-0.1.0-linux-x86_64.AppImage.tar.gz',
    )
  })

  it('refuses an unsigned manifest', async () => {
    const { output } = await fixture()
    await expect(
      writeUpdaterManifest({ directory: output, version: VERSION }),
    ).rejects.toThrow('Missing updater signature')
  })

  it('rejects a tampered artifact', async () => {
    const { input, output } = await fixture()
    await collectAssets({ inputDirs: [input], outputDir: output, version: VERSION })
    await writeFile(join(output, 'hermes-ygg-app-0.1.0-linux-amd64.deb'), 'tampered')
    await expect(verifyChecksums(output)).rejects.toThrow('Checksum mismatch')
  })

  it('rejects a complete desktop set without the Android APK', async () => {
    const { input, output } = await fixture()
    await rm(join(input, 'hermes-ygg-app_0.1.0_arm64.apk'))
    await expect(
      collectAssets({ inputDirs: [input], outputDir: output, version: VERSION }),
    ).rejects.toThrow('Missing android/arm64 apk artifact.')
  })

  it('rejects an incomplete artifact set', async () => {
    const input = await temporary()
    await writeFile(join(input, 'Hermes Ygg App_0.1.0_x64-setup.exe'), 'only windows')
    await expect(
      collectAssets({ inputDirs: [input], outputDir: await temporary(), version: VERSION }),
    ).rejects.toThrow('Missing')
  })
})
