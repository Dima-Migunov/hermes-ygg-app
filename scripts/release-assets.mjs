import { createHash } from 'node:crypto'
import { copyFile, mkdir, readdir, readFile, rm, writeFile } from 'node:fs/promises'
import { basename, join, resolve } from 'node:path'
import manifest from '../sidecar/manifest.json' with { type: 'json' }

export const APP_NAME = 'hermes-ygg-app'
export const UPDATER_REPOSITORY = 'Dima-Migunov/hermes-ygg-app'

/**
 * The single source of truth for release asset naming. `kind` is the Tauri
 * bundle (or its updater signature / archive) and `arch` its published arch.
 */
export const RELEASE_ASSETS = Object.freeze([
  Object.freeze({ kind: 'exe', platform: 'win', arch: 'x64' }),
  Object.freeze({ kind: 'exe.sig', platform: 'win', arch: 'x64' }),
  Object.freeze({ kind: 'dmg', platform: 'mac', arch: 'arm64' }),
  Object.freeze({ kind: 'app.tar.gz', platform: 'mac', arch: 'arm64' }),
  Object.freeze({ kind: 'app.tar.gz.sig', platform: 'mac', arch: 'arm64' }),
  Object.freeze({ kind: 'AppImage', platform: 'linux', arch: 'x86_64' }),
  Object.freeze({ kind: 'AppImage.tar.gz', platform: 'linux', arch: 'x86_64' }),
  Object.freeze({ kind: 'AppImage.tar.gz.sig', platform: 'linux', arch: 'x86_64' }),
  Object.freeze({ kind: 'AppImage', platform: 'linux', arch: 'arm64' }),
  Object.freeze({ kind: 'AppImage.tar.gz', platform: 'linux', arch: 'arm64' }),
  Object.freeze({ kind: 'AppImage.tar.gz.sig', platform: 'linux', arch: 'arm64' }),
  Object.freeze({ kind: 'deb', platform: 'linux', arch: 'amd64' }),
  Object.freeze({ kind: 'deb', platform: 'linux', arch: 'arm64' }),
  // The APK is side-loaded: it is checksummed and published with the
  // release but never enters the updater manifest (no in-app install).
  Object.freeze({ kind: 'apk', platform: 'android', arch: 'arm64' }),
  Object.freeze({ kind: 'json', platform: 'all', arch: 'all' }),
])

export const EXTRA_ASSETS = Object.freeze([
  'SHA256SUMS.txt',
  'LICENSE-yggdrasil.txt',
  'YGGSTACK-NOTICE.txt',
])

const UPDATER_PLATFORMS = Object.freeze([
  { target: 'windows-x86_64', kind: 'exe', arch: 'x64', signature: 'exe.sig' },
  { target: 'darwin-aarch64', kind: 'app.tar.gz', arch: 'arm64', signature: 'app.tar.gz.sig' },
  {
    target: 'linux-x86_64',
    kind: 'AppImage.tar.gz',
    arch: 'x86_64',
    signature: 'AppImage.tar.gz.sig',
  },
  {
    target: 'linux-aarch64',
    kind: 'AppImage.tar.gz',
    arch: 'arm64',
    signature: 'AppImage.tar.gz.sig',
  },
])

export function publishedName({ kind, version, arch }) {
  if (kind === 'json') return 'latest.json'
  const asset = RELEASE_ASSETS.find((entry) => entry.kind === kind && entry.arch === arch)
  if (!asset) throw new Error(`Unsupported release asset: ${kind}/${arch}`)
  return `${APP_NAME}-${version}-${asset.platform}-${asset.arch}.${kind}`
}

export function expectedAssetNames(version) {
  return [
    ...RELEASE_ASSETS.map((asset) => publishedName({ ...asset, version })),
    ...EXTRA_ASSETS,
  ].sort()
}

const ASSET_SUFFIXES = [
  ['app.tar.gz.sig', { kind: 'app.tar.gz.sig', platform: 'mac', arch: 'arm64' }],
  ['app.tar.gz', { kind: 'app.tar.gz', platform: 'mac', arch: 'arm64' }],
  ['AppImage.tar.gz.sig', { kind: 'AppImage.tar.gz.sig', platform: 'linux' }],
  ['AppImage.tar.gz', { kind: 'AppImage.tar.gz', platform: 'linux' }],
  ['.exe.sig', { kind: 'exe.sig', platform: 'win', arch: 'x64' }],
  ['.exe', { kind: 'exe', platform: 'win', arch: 'x64' }],
  ['.dmg', { kind: 'dmg', platform: 'mac', arch: 'arm64' }],
  ['.AppImage', { kind: 'AppImage', platform: 'linux' }],
  ['.deb', { kind: 'deb', platform: 'linux' }],
  ['.apk', { kind: 'apk', platform: 'android', arch: 'arm64' }],
]

function classify(name) {
  if (name === 'latest.json') return { kind: 'json', platform: 'all', arch: 'all' }
  const match = ASSET_SUFFIXES.find(([suffix]) => name.endsWith(suffix))
  if (!match) return null
  const [, asset] = match
  const lower = name.toLowerCase()
  if (asset.kind === 'deb') {
    return { ...asset, arch: /aarch64|arm64/.test(lower) ? 'arm64' : 'amd64' }
  }
  if (asset.platform === 'linux') {
    return { ...asset, arch: /aarch64|arm64/.test(lower) ? 'arm64' : 'x86_64' }
  }
  return asset
}

async function listFiles(directory) {
  const entries = await readdir(directory, { withFileTypes: true })
  const files = []
  for (const entry of entries) {
    const path = join(directory, entry.name)
    if (entry.isDirectory()) files.push(...(await listFiles(path)))
    else files.push(path)
  }
  return files
}

async function sha256(path) {
  return createHash('sha256').update(await readFile(path)).digest('hex')
}

export function yggstackNotice() {
  const lines = [
    `This release bundles yggstack ${manifest.version}.`,
    `Source: ${manifest.source}`,
    `Release artifacts: ${manifest.release}`,
    '',
    'Bundled sidecar SHA-256 digests:',
    ...Object.entries(manifest.assets).map(
      ([triple, asset]) => `  yggstack-${triple}  ${asset.sha256}`,
    ),
    '',
    'yggstack and Yggdrasil are licensed under the LGPL-3.0; see LICENSE-yggdrasil.txt.',
  ]
  return `${lines.join('\n')}\n`
}

/** Writes the signed update manifest Tauri's updater reads from the latest release. */
export async function writeUpdaterManifest({
  directory,
  version,
  repository = process.env.GITHUB_REPOSITORY || UPDATER_REPOSITORY,
  pubDate = new Date().toISOString(),
}) {
  if (typeof version !== 'string' || version.length === 0) {
    throw new Error('A version is required.')
  }

  const base = `https://github.com/${repository}/releases/download/v${version}`
  const platforms = {}
  for (const entry of UPDATER_PLATFORMS) {
    const signatureName = publishedName({
      kind: entry.signature,
      version,
      arch: entry.arch,
    })
    let signature
    try {
      signature = (await readFile(join(directory, signatureName), 'utf8')).trim()
    } catch {
      throw new Error(`Missing updater signature for ${entry.target}: ${signatureName}`)
    }
    if (signature.length === 0) {
      throw new Error(`Empty updater signature for ${entry.target}: ${signatureName}`)
    }
    platforms[entry.target] = {
      signature,
      url: `${base}/${publishedName({ kind: entry.kind, version, arch: entry.arch })}`,
    }
  }

  const updaterManifest = { version, pub_date: pubDate, platforms }
  await writeFile(
    join(directory, 'latest.json'),
    `${JSON.stringify(updaterManifest, null, 2)}\n`,
  )
  return updaterManifest
}

export async function collectAssets({
  inputDirs,
  outputDir,
  version,
  licensePath = resolve(import.meta.dirname, '..', 'sidecar', 'LICENSE-yggdrasil.txt'),
}) {
  if (!Array.isArray(inputDirs) || inputDirs.length === 0) {
    throw new Error('At least one input directory is required.')
  }
  if (!version) throw new Error('A version is required.')

  await rm(outputDir, { recursive: true, force: true })
  await mkdir(outputDir, { recursive: true })

  const seen = new Set()
  for (const inputDir of inputDirs) {
    for (const path of await listFiles(inputDir)) {
      const classified = classify(basename(path))
      if (!classified || classified.kind === 'json') continue
      const key = `${classified.platform}:${classified.arch}:${classified.kind}`
      if (seen.has(key)) {
        throw new Error(`More than one ${classified.kind} was found for ${key}.`)
      }
      seen.add(key)
      await copyFile(path, join(outputDir, publishedName({ ...classified, version })))
    }
  }

  for (const asset of RELEASE_ASSETS) {
    if (asset.kind === 'json') continue
    if (!seen.has(`${asset.platform}:${asset.arch}:${asset.kind}`)) {
      throw new Error(`Missing ${asset.platform}/${asset.arch} ${asset.kind} artifact.`)
    }
  }

  await writeUpdaterManifest({ directory: outputDir, version })
  await copyFile(licensePath, join(outputDir, 'LICENSE-yggdrasil.txt'))
  await writeFile(join(outputDir, 'YGGSTACK-NOTICE.txt'), yggstackNotice())

  const checksums = []
  for (const path of await listFiles(outputDir)) {
    checksums.push(`${await sha256(path)}  ${basename(path)}`)
  }
  await writeFile(
    join(outputDir, 'SHA256SUMS.txt'),
    `${[
      ...checksums,
      ...Object.entries(manifest.assets).map(
        ([triple, asset]) => `${asset.sha256}  yggstack-${triple}`,
      ),
    ]
      .sort()
      .join('\n')}\n`,
  )

  return readdir(outputDir)
}

export async function verifyChecksums(directory) {
  const text = await readFile(join(directory, 'SHA256SUMS.txt'), 'utf8')
  const entries = text
    .trim()
    .split('\n')
    .filter(Boolean)
    .map((line) => {
      const [digest, name] = line.split(/\s{2}/)
      return { digest, name }
    })
  if (entries.length === 0) throw new Error('SHA256SUMS.txt is empty.')

  for (const entry of entries) {
    if (entry.name.startsWith('yggstack-')) {
      const triple = entry.name.slice('yggstack-'.length)
      const asset = manifest.assets[triple]
      if (!asset) throw new Error(`Unknown sidecar entry: ${entry.name}`)
      if (asset.sha256 !== entry.digest) {
        throw new Error(`Sidecar checksum mismatch for ${entry.name}.`)
      }
      continue
    }
    const actual = await sha256(join(directory, entry.name))
    if (actual !== entry.digest) {
      throw new Error(`Checksum mismatch for ${entry.name}.`)
    }
  }
  return entries.length
}
