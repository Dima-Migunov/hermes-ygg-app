import { readFileSync, writeFileSync } from 'node:fs'
import { resolve } from 'node:path'

const root = resolve(import.meta.dirname, '..')
const packagePath = resolve(root, 'package.json')
const tauriConfigPath = resolve(root, 'src-tauri/tauri.conf.json')
const cargoManifestPath = resolve(root, 'src-tauri/Cargo.toml')
const packageLockPath = resolve(root, 'package-lock.json')
const cargoLockPath = resolve(root, 'src-tauri/Cargo.lock')
const androidPropsPath = resolve(root, 'src-tauri/gen/android/app/tauri.properties')
const CARGO_PACKAGE_NAME = 'hermes-ygg-app'

const mode = process.argv[2]
if (mode !== 'sync' && mode !== 'check') {
  throw new Error('Usage: node scripts/tauri-version.mjs <sync|check>')
}

function readPackageVersion() {
  const version = JSON.parse(readFileSync(packagePath, 'utf8')).version
  if (typeof version !== 'string' || version.length === 0) {
    throw new Error('package.json does not contain a version.')
  }
  return version
}

function readCargoManifestVersion(text) {
  return text.match(/^\[package\][\s\S]*?^version\s*=\s*"([^"]+)"/m)?.[1]
}

function writeCargoManifestVersion(text, version) {
  return text.replace(
    /(^\[package\][\s\S]*?^version\s*=\s*)"[^"]+"/m,
    (_match, prefix) => `${prefix}"${version}"`,
  )
}

function readCargoLockVersion(text, name) {
  for (const block of text.split('[[package]]')) {
    if (block.match(/^\s*name\s*=\s*"([^"]+)"/m)?.[1] !== name) continue
    return block.match(/^\s*version\s*=\s*"([^"]+)"/m)?.[1]
  }
  return undefined
}

function writeCargoLockVersion(text, name, version) {
  return text
    .split('[[package]]')
    .map((block) =>
      block.match(/^\s*name\s*=\s*"([^"]+)"/m)?.[1] === name
        ? block.replace(/(^\s*version\s*=\s*)"[^"]+"/m, `$1"${version}"`)
        : block,
    )
    .join('[[package]]')
}

function readTauriVersion() {
  return JSON.parse(readFileSync(tauriConfigPath, 'utf8')).version
}

function writeTauriVersion(version) {
  const config = JSON.parse(readFileSync(tauriConfigPath, 'utf8'))
  config.version = version
  writeFileSync(tauriConfigPath, `${JSON.stringify(config, null, 2)}\n`)
}

/**
 * The generated Android properties (present after a local Android build,
 * absent on a fresh checkout where the Tauri CLI regenerates them from
 * tauri.conf.json). When present, its versionName must agree too.
 */
function readAndroidVersionName(text) {
  return text.match(/^tauri\.android\.versionName=(.+)$/m)?.[1]
}

function writeAndroidVersionName(text, version) {
  return text.replace(
    /^tauri\.android\.versionName=.+$/m,
    `tauri.android.versionName=${version}`,
  )
}

let androidProps = ''
try {
  androidProps = readFileSync(androidPropsPath, 'utf8')
} catch (error) {
  if (error.code !== 'ENOENT') throw error
}
const androidVersionName = androidProps ? readAndroidVersionName(androidProps) : undefined

function checkPackageLock(version) {
  try {
    const lock = JSON.parse(readFileSync(packageLockPath, 'utf8'))
    if (lock.version !== version || lock.packages?.['']?.version !== version) {
      throw new Error('package-lock.json version does not match package.json.')
    }
  } catch (error) {
    if (error.code === 'ENOENT') return
    throw error
  }
}

function writePackageLock(version) {
  try {
    const lock = JSON.parse(readFileSync(packageLockPath, 'utf8'))
    lock.version = version
    if (lock.packages?.['']) lock.packages[''].version = version
    writeFileSync(packageLockPath, `${JSON.stringify(lock, null, 2)}\n`)
  } catch (error) {
    if (error.code !== 'ENOENT') throw error
  }
}

const version = readPackageVersion()
const cargoManifest = readFileSync(cargoManifestPath, 'utf8')
const cargoManifestVersion = readCargoManifestVersion(cargoManifest)
const tauriVersion = readTauriVersion()
let cargoLock = ''
try {
  cargoLock = readFileSync(cargoLockPath, 'utf8')
} catch (error) {
  if (error.code !== 'ENOENT') throw error
}
const cargoLockVersion = cargoLock ? readCargoLockVersion(cargoLock, CARGO_PACKAGE_NAME) : version

if (mode === 'check') {
  if (cargoManifestVersion !== version) {
    throw new Error(
      `src-tauri/Cargo.toml version ${cargoManifestVersion} does not match package.json ${version}. Run npm run tauri:sync.`,
    )
  }
  if (tauriVersion !== version) {
    throw new Error(
      `src-tauri/tauri.conf.json version ${tauriVersion} does not match package.json ${version}. Run npm run tauri:sync.`,
    )
  }
  if (cargoLockVersion !== version) {
    throw new Error(
      `src-tauri/Cargo.lock version ${cargoLockVersion} does not match package.json ${version}. Run npm run tauri:sync.`,
    )
  }
  if (androidProps && androidVersionName !== version) {
    throw new Error(
      `src-tauri/gen/android/app/tauri.properties versionName ${androidVersionName} does not match package.json ${version}. Run npm run tauri:sync.`,
    )
  }
  checkPackageLock(version)
  console.log(`Versions agree on ${version}.`)
} else {
  writeFileSync(cargoManifestPath, writeCargoManifestVersion(cargoManifest, version))
  writeTauriVersion(version)
  if (cargoLock) writeFileSync(cargoLockPath, writeCargoLockVersion(cargoLock, CARGO_PACKAGE_NAME, version))
  if (androidProps) writeFileSync(androidPropsPath, writeAndroidVersionName(androidProps, version))
  writePackageLock(version)
  console.log(`Synced version ${version}.`)
}
