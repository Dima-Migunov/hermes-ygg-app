# Release

## Versioning

`package.json` is the version source. On every version bump run:

```bash
npm run tauri:sync
npm run tauri:check
```

`tauri:sync` rewrites `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`,
`package-lock.json`, the `hermes-ygg-app` entry in `src-tauri/Cargo.lock`, and
the generated Android `versionName` when `src-tauri/gen/android/app/tauri.properties`
exists locally. `tauri:check` fails on any mismatch, including that generated
Android file. Builds never mutate these files (the Tauri CLI regenerates the
Android properties from `tauri.conf.json` at APK build time).

## Updater signing key

Desktop updates are verified with the Tauri updater. One key pair is generated
once, and only the public half is committed:

```bash
npx tauri signer generate -w ~/.tauri/hermes-ygg-updater.key
```

1. Paste the printed public key into `plugins.updater.pubkey` in
   `src-tauri/tauri.conf.json`. The committed placeholder must be replaced
   before the first real release; while it is in place update checks fail
   closed and the app keeps working.
2. Store the private key file contents in the `TAURI_SIGNING_PRIVATE_KEY`
   GitHub Actions secret and its password in
   `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.
3. The release workflow refuses to package when either secret is missing.

The manifest endpoint is
`https://github.com/Dima-Migunov/hermes-ygg-app/releases/latest/download/latest.json`.

## Automatic and tag-triggered releases

`release.yml` runs on pushes to `main` and for `v*` tags. The `check` job
computes the tag `v` plus the `package.json` version. On a `main` push it skips
the release when that tag or GitHub Release already exists; on a `v*` tag push
it fails before packaging when the tag does not match. The workflow then:

1. runs `verify.yml`;
2. builds Windows x64 NSIS, macOS arm64 DMG, and Linux x64/arm64 AppImage and
   deb on four runners, with updater archives and signatures;
3. builds the signed Android arm64 APK on a Linux runner (see below);
4. collects the installers plus the updater artifacts and the APK, renames
   them `hermes-ygg-app-<version>-<os>-<arch>.<ext>`;
5. writes the signed `latest.json` with one entry per desktop target (the
   APK is side-loaded and never enters the updater manifest);
6. fills `SHA256SUMS.txt` (every artifact and the sidecar digests),
   `LICENSE-yggdrasil.txt`, and `YGGSTACK-NOTICE.txt`;
7. verifies the 18-asset set and publishes the GitHub release.

A missing updater key, an unsigned manifest, a missing signature, missing
Android signing material, or an incomplete target set fails before
publication.

## Local package

```bash
node scripts/fetch-yggstack.mjs
npm run package
```

On Linux, `package` builds the deb through Tauri and the minimal AppImage
through `scripts/build-appimage.sh`, which also writes the updater `.tar.gz`.
Without `TAURI_SIGNING_PRIVATE_KEY` the script passes `--no-sign`, so a local
installer build works but has no updater artifacts; a release rehearsal needs
the updater key.

To rehearse the release assembly with local artifacts:

```bash
node scripts/collect-release-assets.mjs --input <dir> --output release --version 0.1.0
node scripts/verify-release-assets.mjs --directory release --version 0.1.0
```

The first command rejects an incomplete, duplicate, or unsigned target set; the
second verifies every checksum and the pinned sidecar digests.

## Android

The Android target (arm64, API 24+) runs the same renderer and Rust backend
as desktop. The Yggdrasil node runs in-process: the Go wrapper in
`android/yggstackmobile` (built on the same pinned yggstack 1.0.7 packages
as the desktop sidecar) is bound with `gomobile` into
`src-tauri/gen/android/app/libs/yggstackmobile.aar` (gitignored, like the
desktop sidecar binaries), and the loopback TCP listener it opens is the
same contract as desktop `-local-tcp`. No `VpnService`, TUN, root, or
foreground service is involved; the manifest declares only the Internet
permission.

Toolchain pins live in `.toolchain.json` (`goVersion`, `gomobileVersion`,
Android platforms/build-tools/NDK) and are single-sourced into CI and the
builder container. Rebuild the container after changing them:

```bash
docker build -f container/Dockerfile -t hermes-ygg-builder .
```

Inside the container (same `docker run` arguments as the README):

```bash
(cd android/yggstackmobile && go test ./...)
bash scripts/build-android-aar.sh
npx tauri android build --apk --target aarch64 --debug
```

`build-android-aar.sh` runs `gomobile init` and then `gomobile bind` for
`android/arm64` at API 24; it needs Go, gomobile, JDK 21, an Android SDK
platform, and `ANDROID_NDK_HOME` (derived from `ANDROID_HOME/ndk/*` when
unset). Modern gomobile also requires the committed
`tool golang.org/x/mobile/cmd/gobind` directive in
`android/yggstackmobile/go.mod`.

### Android signing secrets

Release signing is driven by CI secrets; the workflow fails before
packaging when any is missing:

| Secret | Contents |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | Base64 of the release `.keystore` file |
| `ANDROID_KEYSTORE_PASSWORD` | Keystore password |
| `ANDROID_KEY_ALIAS` | Key alias inside the keystore |
| `ANDROID_KEY_PASSWORD` | Alias (key) password |

The workflow decodes the keystore to the runner temp directory and writes
`src-tauri/gen/android/key.properties` from these values. That file is
gitignored and must never hold committed passwords; a comment-only local
file simply selects the debug signing fallback below. To
verify a built APK locally:

```bash
"$ANDROID_HOME/build-tools/$(node -p "require('./.toolchain.json').androidBuildTools[0]")/apksigner" \
  verify --print-certs <path-to-apk>
```

For local debug builds a comment-only `key.properties` falls back to the
debug signing config, so the APK installs on a developer device but must
not be published.

### Installing (side-loading)

Download `hermes-ygg-app-<version>-android-arm64.apk` from the GitHub
release and install it from the browser/files app (allow installs from
that source when prompted), or with:

```bash
adb install hermes-ygg-app-<version>-android-arm64.apk
```

Updates are manual: the in-app updater check on Android only links to the
release page. Installing a newer APK signed with the same keystore over
the old one preserves app data (identity key, config, history).

## Moving the yggstack pin

1. Record the new asset URLs and SHA-256 digests in `sidecar/manifest.json`.
2. Run `node scripts/fetch-yggstack.mjs` and rebuild.
3. The release notice and checksums pick up the manifest automatically.
