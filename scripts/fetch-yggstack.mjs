import { createHash } from 'node:crypto'
import { chmod, mkdir, rename, rm, writeFile } from 'node:fs/promises'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import manifest from '../sidecar/manifest.json' with { type: 'json' }

const root = resolve(import.meta.dirname, '..')

const TRIPLES = {
  'linux:x64': 'x86_64-unknown-linux-gnu',
  'linux:arm64': 'aarch64-unknown-linux-gnu',
  'darwin:arm64': 'aarch64-apple-darwin',
  'win32:x64': 'x86_64-pc-windows-msvc',
}

export function targetFor(platform = process.platform, arch = process.arch) {
  const triple = TRIPLES[`${platform}:${arch}`]
  if (!triple) {
    throw new Error(`No pinned yggstack asset for ${platform}/${arch}.`)
  }
  return triple
}

export function destinationFor(triple) {
  const suffix = triple.includes('windows') ? '.exe' : ''
  return resolve(root, 'src-tauri', 'binaries', `yggstack-${triple}${suffix}`)
}

export function verifyDigest(bytes, expected) {
  const actual = createHash('sha256').update(bytes).digest('hex')
  if (actual !== expected) {
    throw new Error(`yggstack checksum mismatch: expected ${expected}, got ${actual}`)
  }
  return actual
}

export async function fetchAsset(triple, { fetcher = fetch } = {}) {
  const asset = manifest.assets[triple]
  if (!asset) throw new Error(`No pinned yggstack asset for ${triple}.`)
  const url = `${manifest.release}/${asset.file}`
  const response = await fetcher(url)
  if (!response.ok) {
    throw new Error(`yggstack download failed with HTTP ${response.status}.`)
  }
  const bytes = Buffer.from(await response.arrayBuffer())
  verifyDigest(bytes, asset.sha256)

  const destination = destinationFor(triple)
  await mkdir(resolve(destination, '..'), { recursive: true })
  const temporary = `${destination}.tmp`
  try {
    await writeFile(temporary, bytes, { mode: 0o755 })
    await chmod(temporary, 0o755)
    await rename(temporary, destination)
  } catch (error) {
    await rm(temporary, { force: true })
    throw error
  }
  return destination
}

async function main() {
  const triple = process.argv.includes('--target')
    ? process.argv[process.argv.indexOf('--target') + 1]
    : targetFor()
  if (!triple) throw new Error('--target requires a Rust target triple.')
  const destination = await fetchAsset(triple)
  console.log(`Pinned yggstack ${manifest.version} -> ${destination}`)
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    console.error(`::error::${error.message}`)
    process.exit(1)
  })
}

export { manifest }
