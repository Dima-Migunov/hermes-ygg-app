import { createHash } from 'node:crypto'
import { copyFile, mkdir, readdir, readFile, rm, writeFile } from 'node:fs/promises'
import { basename, join, resolve } from 'node:path'
import manifest from '../sidecar/manifest.json' with { type: 'json' }

export const APP_NAME = 'hermes-ygg-app'

export const RELEASE_ASSETS = Object.freeze([
  Object.freeze({ kind: 'exe', platform: 'win', arch: 'x64' }),
  Object.freeze({ kind: 'dmg', platform: 'mac', arch: 'arm64' }),
  Object.freeze({ kind: 'AppImage', platform: 'linux', arch: 'x86_64' }),
  Object.freeze({ kind: 'AppImage', platform: 'linux', arch: 'arm64' }),
  Object.freeze({ kind: 'deb', platform: 'linux', arch: 'amd64' }),
  Object.freeze({ kind: 'deb', platform: 'linux', arch: 'arm64' }),
])

export const EXTRA_ASSETS = Object.freeze([
  'SHA256SUMS.txt',
  'LICENSE-yggdrasil.txt',
  'YGGSTACK-NOTICE.txt',
])

export function publishedName({ kind, version, arch }) {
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

function classify(name) {
  const lower = name.toLowerCase()
  if (name.endsWith('.exe') && lower.includes('setup')) {
    return { kind: 'exe', platform: 'win', arch: 'x64' }
  }
  if (name.endsWith('.dmg')) return { kind: 'dmg', platform: 'mac', arch: 'arm64' }
  if (name.endsWith('.AppImage')) {
    return {
      kind: 'AppImage',
      platform: 'linux',
      arch: /aarch64|arm64/.test(lower) ? 'arm64' : 'x86_64',
    }
  }
  if (name.endsWith('.deb')) {
    return {
      kind: 'deb',
      platform: 'linux',
      arch: /arm64|aarch64/.test(lower) ? 'arm64' : 'amd64',
    }
  }
  return null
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
  const checksums = []
  for (const inputDir of inputDirs) {
    for (const path of await listFiles(inputDir)) {
      const name = basename(path)
      const classified = classify(name)
      if (!classified) continue
      const key = `${classified.platform}:${classified.arch}:${classified.kind}`
      if (seen.has(key)) {
        throw new Error(`More than one ${classified.kind} was found for ${key}.`)
      }
      seen.add(key)
      const destination = join(outputDir, publishedName({ ...classified, version }))
      await copyFile(path, destination)
      checksums.push(`${await sha256(destination)}  ${basename(destination)}`)
    }
  }

  for (const asset of RELEASE_ASSETS) {
    if (!seen.has(`${asset.platform}:${asset.arch}:${asset.kind}`)) {
      throw new Error(`Missing ${asset.platform}/${asset.arch} ${asset.kind} artifact.`)
    }
  }

  await copyFile(licensePath, join(outputDir, 'LICENSE-yggdrasil.txt'))
  await writeFile(join(outputDir, 'YGGSTACK-NOTICE.txt'), yggstackNotice())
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
