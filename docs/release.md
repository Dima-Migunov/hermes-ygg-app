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

## Tag-driven release

`release.yml` runs only for `v*` tags. A `check` job fails before packaging when
the tag does not equal `v` plus the `package.json` version. The workflow then:

1. runs `verify.yml`;
2. builds Windows x64 NSIS, macOS arm64 DMG, and Linux x64/arm64 AppImage and
   deb on four runners, with updater archives and signatures;
3. collects the installers plus the updater artifacts, renames them
   `hermes-ygg-app-<version>-<os>-<arch>.<ext>`;
4. writes the signed `latest.json` with one entry per desktop target;
5. fills `SHA256SUMS.txt` (every artifact and the sidecar digests),
   `LICENSE-yggdrasil.txt`, and `YGGSTACK-NOTICE.txt`;
6. verifies the 17-asset set and publishes the GitHub release.

A missing updater key, an unsigned manifest, a missing signature, or an
incomplete target set fails before publication.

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

## Moving the yggstack pin

1. Record the new asset URLs and SHA-256 digests in `sidecar/manifest.json`.
2. Run `node scripts/fetch-yggstack.mjs` and rebuild.
3. The release notice and checksums pick up the manifest automatically.
