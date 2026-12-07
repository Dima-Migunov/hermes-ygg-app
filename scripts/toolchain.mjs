import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

const root = resolve(import.meta.dirname, '..')

/** The single source for the Node.js pin: `.nvmrc`. */
export function nodeVersion() {
  return readFileSync(resolve(root, '.nvmrc'), 'utf8').trim()
}

if (process.argv[1] && process.argv[1].endsWith('toolchain.mjs')) {
  if (process.argv[2] === 'node') {
    console.log(nodeVersion())
  } else {
    throw new Error('Usage: node scripts/toolchain.mjs node')
  }
}
