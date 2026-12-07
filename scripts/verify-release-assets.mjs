import { pathToFileURL } from 'node:url'
import { expectedAssetNames, verifyChecksums } from './release-assets.mjs'
import { readdir } from 'node:fs/promises'

function parseArguments(argv) {
  let directory = 'release'
  let version
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index]
    const value = argv[index + 1]
    if (argument === '--directory') {
      if (!value) throw new Error('--directory requires a path.')
      directory = value
      index += 1
    } else if (argument === '--version') {
      if (!value) throw new Error('--version requires a value.')
      version = value.replace(/^v/, '')
      index += 1
    } else {
      throw new Error(`Unknown argument: ${argument}`)
    }
  }
  if (!version) throw new Error('--version is required.')
  return { directory, version }
}

async function main() {
  const { directory, version } = parseArguments(process.argv.slice(2))
  const present = (await readdir(directory)).sort()
  const expected = expectedAssetNames(version)
  const missing = expected.filter((name) => !present.includes(name))
  const extra = present.filter((name) => !expected.includes(name))
  if (missing.length > 0) throw new Error(`Missing release assets: ${missing.join(', ')}`)
  if (extra.length > 0) throw new Error(`Unexpected release assets: ${extra.join(', ')}`)
  const verified = await verifyChecksums(directory)
  console.log(`Verified ${present.length} release assets and ${verified} checksums.`)
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main().catch((error) => {
    console.error(`::error::${error.message}`)
    process.exit(1)
  })
}
