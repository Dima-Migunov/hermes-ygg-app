import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import {
  androidPackages,
  androidSdkLevels,
  gomobileVersion,
  goVersion,
  nodeVersion,
} from '../../scripts/toolchain.mjs'

const root = resolve(import.meta.dirname, '..', '..')
const read = (path) => readFileSync(resolve(root, path), 'utf8')

describe('toolchain pins', () => {
  it('keeps .nvmrc, package engines, and the container in sync', () => {
    const node = nodeVersion()
    expect(JSON.parse(read('package.json')).engines.node).toBe(`>=${node}`)
    expect(read('container/Dockerfile')).toContain(`ARG NODE_VERSION=${node}`)
    expect(node).toMatch(/^\d+\.\d+\.\d+$/)
  })

  it('derives the Android SDK levels from the committed Gradle project', () => {
    const levels = androidSdkLevels()
    const gradle = read('src-tauri/gen/android/app/build.gradle.kts')
    expect(gradle).toContain(`compileSdk = ${levels.compileSdk}`)
    expect(gradle).toContain(`minSdk = ${levels.minSdk}`)
    expect(gradle).toContain(`targetSdk = ${levels.targetSdk}`)
    expect(levels.minSdk).toBe(24)
  })

  it('keeps the Android and Go packages single-sourced for CI and the container', () => {
    const packages = androidPackages()
    const toolchain = JSON.parse(read('.toolchain.json'))
    expect(packages.platforms).toEqual(toolchain.androidPlatforms)
    expect(packages.buildTools).toEqual(toolchain.androidBuildTools)
    expect(packages.ndk).toBe(toolchain.androidNdk)

    const workflow = read('.github/workflows/release.yml')
    expect(workflow).toContain('node scripts/toolchain.mjs sdkmanager')
    expect(workflow).toContain('node scripts/toolchain.mjs ndk')
    expect(workflow).toContain('node scripts/toolchain.mjs go')
    expect(workflow).toContain('node scripts/toolchain.mjs gomobile')
    expect(workflow).not.toContain('platforms;android-')

    const container = read('container/Dockerfile')
    expect(container).toContain('/tmp/.toolchain.json')
    expect(container).toContain(`ARG GO_VERSION=${goVersion()}`)
    expect(container).toContain(`ARG GOMOBILE_VERSION=${gomobileVersion()}`)
    expect(goVersion()).toBe(toolchain.goVersion)
    expect(gomobileVersion()).toBe(toolchain.gomobileVersion)
    expect(container).not.toMatch(/build-tools;37\.0\.0/)
  })

  it('keeps the version manifests in sync', () => {
    const version = JSON.parse(read('package.json')).version
    expect(JSON.parse(read('src-tauri/tauri.conf.json')).version).toBe(version)
    expect(read('src-tauri/Cargo.toml')).toMatch(
      new RegExp(`\\[package\\][\\s\\S]*?version = "${version.replace(/\./g, '\\.')}"`),
    )
  })
})
