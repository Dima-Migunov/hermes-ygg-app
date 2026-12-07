# Release

## Versioning

`package.json` is the version source. On every version bump run:

```bash
npm run tauri:sync
npm run tauri:check
```

`tauri:sync` rewrites `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`,
`package-lock.json`, and the `hermes-ygg-app` entry in `src-tauri/Cargo.lock`.
Builds never mutate these files.

## Tag-driven release

`release.yml` runs only for `v*` tags. A `check` job fails before packaging when
the tag does not equal `v` plus the `package.json` version. The workflow then:

1. runs `verify.yml`;
2. builds Windows x64 NSIS, macOS arm64 DMG, and Linux x64/arm64 AppImage and
   deb on four runners;
3. collects the six installers, renames them
   `hermes-ygg-app-<version>-<os>-<arch>.<ext>`;
4. writes `SHA256SUMS.txt` (installers and sidecar digests),
   `LICENSE-yggdrasil.txt`, and `YGGSTACK-NOTICE.txt`;
5. verifies the set and publishes the GitHub release.

No Android, macOS x64, Windows arm64, updater manifest, or signature asset is
produced.

## Local package

```bash
node scripts/fetch-yggstack.mjs
npm run package
```

On Linux, `package` builds the deb and the minimal AppImage through
`scripts/build-appimage.sh`; the AppImage relies on the system WebKitGTK 4.1
runtime to stay small.

To rehearse the release assembly with local artifacts:

```bash
node scripts/collect-release-assets.mjs --input <dir> --output release --version 0.1.0
node scripts/verify-release-assets.mjs --directory release --version 0.1.0
```

The first command rejects an incomplete or duplicate target set; the second
verifies every checksum and the pinned sidecar digests.

## Moving the yggstack pin

1. Record the new asset URLs and SHA-256 digests in `sidecar/manifest.json`.
2. Run `node scripts/fetch-yggstack.mjs` and rebuild.
3. The release notice and checksums pick up the manifest automatically.
