# Sidecar

The app bundles one pinned `yggstack` executable and runs it as an unprivileged
child process. No system-wide Yggdrasil install, TUN device, root access, or
system service is used.

## Pin

`sidecar/manifest.json` is the single source for the pinned version, the
per-target release file, and its SHA-256 digest:

- `x86_64-unknown-linux-gnu` → `yggstack-linux-amd64-static`
- `aarch64-unknown-linux-gnu` → `yggstack-linux-arm64-static`
- `aarch64-apple-darwin` → `yggstack-darwin-arm64`
- `x86_64-pc-windows-msvc` → `yggstack-windows-amd64.exe`

`scripts/fetch-yggstack.mjs` downloads the asset for the current host or
`--target <triple>`, verifies the digest, and writes
`src-tauri/binaries/yggstack-<triple>` (plus `.exe` on Windows). Tauri packages
that file through `externalBin` as `yggstack` next to the application
executable.

To move the pin: publish the upstream asset, record its digest in
`sidecar/manifest.json`, run `node scripts/fetch-yggstack.mjs`, and rebuild.

## Integrity

Before every spawn the app verifies the executable:

- Linux and Windows: SHA-256 against the embedded manifest.
- macOS release builds: the app bundle's code signature
  (`codesign --verify --deep --strict`), because Tauri signing rewrites the
  Mach-O bytes.

A failed check refuses to start the sidecar and reports an installation error.
The upstream digest is also checked at build time by `fetch-yggstack.mjs`.

## Configuration

`ygg.conf` is composed on every start with mode `0600`:

- the persisted `ygg.key`,
- at least one peer from `sidecar/peers.txt`,
- `AdminListen: none`,
- no `-autoconf` (which would generate a new identity on every start).

With a ticket the command adds:

```
-local-tcp 127.0.0.1:<local-port>:[<server-address>]:<server-port>
```

Without a valid ticket the node still runs without `-local-tcp` and the app
reports `disconnected`.

## Stub executable

`src-tauri/src/bin/yggstack-stub.rs` is a test double behind the `stub` Cargo
feature. It answers `-genconf`, `-address`, and `-publickey`, and listens on the
`-local-tcp` port. The manager integration test runs it directly:

```bash
cargo test --manifest-path src-tauri/Cargo.toml --features stub --test sidecar_manager
```

It reproduces a ready sidecar, a crash/restart with backoff, and a clean stop.
The feature is off for normal builds, so the stub is never bundled into an
installer.
