# Hermes Ygg App

Desktop client for the Hermes Agent Yggdrasil channel.
One installer, zero network setup: the app bundles a pinned `yggstack` userspace
node, joins the public Yggdrasil network, and streams chat over the channel's
signed-hello protocol.

- Windows x64 (NSIS)
- macOS arm64 (DMG)
- Linux x64 and arm64 (AppImage and deb)

The app needs no system-wide Yggdrasil install, TUN device, root access, or
tunnel.

## Install

Download the installer for your platform from the latest GitHub release:

| Platform | Asset |
| --- | --- |
| Windows x64 | `hermes-ygg-app-<version>-win-x64.exe` |
| macOS arm64 | `hermes-ygg-app-<version>-mac-arm64.dmg` |
| Linux x64 | `hermes-ygg-app-<version>-linux-x86_64.AppImage` / `.deb` |
| Linux arm64 | `hermes-ygg-app-<version>-linux-arm64.AppImage` / `.deb` |

`SHA256SUMS.txt` covers every installer and the bundled sidecar.
`LICENSE-yggdrasil.txt` and `YGGSTACK-NOTICE.txt` carry the LGPL-3.0 and source
information for `yggstack`.

Linux packages need WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`). The deb declares it;
for the AppImage install it with your distribution's package manager.

## First run

1. Open **Settings**.
2. Copy the **client public key**.
3. On the Hermes host, allowlist it:

   ```
   /ygg_allow <client public key>
   ```

4. Copy the dial ticket from `/ygg_info` and paste it into the ticket field:

   ```
   ygg://[200:...]:4242?key=<server public key>
   ```

5. Save the ticket. The status moves to **Connected** and chat is enabled.

The ticket address is derived from its key and verified locally, so a mistyped
or mismatched ticket is rejected before connecting. The client key is stable
across restarts; if you delete `ygg.key`, the public key changes and the
operator must allowlist the new one.

## Features

- Streaming Markdown responses with a composer disabled while a turn runs.
- Local sessions: create, switch, and restore chats across restarts.
- Model picker backed by the channel's bounded model catalog; selection runs
  `/model <model> --provider <slug>` through the gateway.
- Copy actions for the client Yggdrasil address and public key.
- Managed files: a Files view lists, downloads, uploads, creates folders in,
  and deletes files on the Hermes host when the server advertises the
  negotiated `managed-files` feature. Older servers show a clear unsupported
  message. Downloads land in the local Downloads folder and show the saved path.
- System / Light / Dark appearance.
- Connection states: disconnected, connecting, connected, error.
- User-safe errors, including the `/ygg_allow` hint for `unauthorized`.
- Android arm64 (API 24+) with an in-process Yggdrasil node; the APK is
  side-loaded, desktop platforms use the bundled `yggstack` sidecar.

## Stopping a response

Stopping a response closes the prompt's TCP connection and suppresses late frames from that request. The partial assistant message stays in the transcript with status `interrupted`, and no error is shown. Stopping also cancels the active Hermes turn on the server. The local session lock is released immediately, while the server briefly reserves the session's slot while cancellation settles. A prompt sent immediately after Stop, or a queued prompt that starts while the server is still busy, that the server rejects with `session_busy` is retried transparently by the client for about 6 seconds, so the follow-up starts once the server accepts it without showing a busy error.

## Development

All builds and tests run in the project container; the host only needs Docker.

```bash
docker build -f container/Dockerfile -t hermes-ygg-builder .
mkdir -p .cache/home .cache/cargo .cache/target .cache/gradle
docker run --rm --cpus=6 -v "$PWD:/work" -w /work --user "$(id -u):$(id -g)" \
  -e HOME=/work/.cache/home -e CARGO_HOME=/work/.cache/cargo \
  -e CARGO_TARGET_DIR=/work/.cache/target -e GRADLE_USER_HOME=/work/.cache/gradle \
  hermes-ygg-builder npm ci
```

Add the same `docker run` arguments (including `--cpus=6`, which caps the container at six
cores so tests don't saturate the host CPU) to the commands below.

| Task | Command |
| --- | --- |
| Typecheck renderer | `npm run typecheck` |
| All JS tests | `npm test` |
| Build renderer | `npm run build` |
| Fetch pinned sidecar | `node scripts/fetch-yggstack.mjs` |
| Rust tests | `cargo test --manifest-path src-tauri/Cargo.toml --features stub` |
| Rust lint | `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --features stub -- -D warnings` |
| Rust format | `cargo fmt --manifest-path src-tauri/Cargo.toml --check` |
| Version consistency | `npm run tauri:check` |
| Platform installers | `npm run package` |
| Android node Go tests | `(cd android/yggstackmobile && go test ./...)` |
| Android node AAR | `bash scripts/build-android-aar.sh` |
| Debug APK | `npx tauri android build --apk --target aarch64 --debug` |

Run the app locally:

```bash
node scripts/fetch-yggstack.mjs
npm run tauri -- dev
```

CI order: `tauri:check` → `typecheck` → `npm test` → `cargo test` →
`clippy` → `fmt`. Tooling details, the sidecar pin, and release steps are in
[docs/development.md](docs/development.md), [docs/sidecar.md](docs/sidecar.md),
and [docs/release.md](docs/release.md).

## Architecture

| Path | Purpose |
| --- | --- |
| `src/renderer/` | React 19 UI, screens, chat model adapter, and generative-UI runtime. No filesystem, key, or network access. |
| `src/shared/` | Frozen `IpcApi` and renderer-facing types. |
| `src-tauri/src/` | Native backend: identity, ticket, protocol client, sidecar, storage, bridge. |
| `sidecar/` | `yggstack` manifest, peer snapshot, license, notice. |
| `scripts/` | Sidecar fetch, packaging, release assembly. |
| `tests/renderer/` | jsdom renderer tests. |
| `tests/release/` | Tooling and release tests. |
| `src-tauri/tests/` | Fake-server and sidecar-manager integration tests. |

The renderer reaches Rust only through the frozen `IpcApi` Tauri commands
(`identity_get`, config, connection, sessions, prompts, attachments, managed
files, downloads, clipboard, notices, updates) and the `prompt:event`,
`connection:status-changed`, `history:changed`, `app:notice`, `updater:state`,
and `download:state` events. Every command checks the `main` window label and
validates its payload. There is no generic filesystem, shell, or HTTP command.

The client runs one `yggstack` child process:

```
yggstack -useconffile <data>/ygg.conf \
  -local-tcp 127.0.0.1:<local-port>:[<server-address>]:<server-port>
```

The config is composed on every start from `ygg.key`, the bundled public-peer
snapshot, and `AdminListen: none`. `-autoconf` is never used.

## Shared renderer

The transport-neutral renderer lives in the library
[`hermes-app-common`](https://github.com/Dima-Migunov/hermes-app-common): the
protocol and stored-model types, attachment validation and bounds, transcript
geometry, composer/model/answer helpers, theme and media hooks, the
generative-UI registry and availability context, the shared Markdown pipeline,
the generic chat reducer and stored-thread mapping, download helpers and
preview caches, composer attachment helpers, the injected-port chat controller
hooks, and the shared React components (`MessageItem`, `MessageAttachments`,
`ServedFiles`, `FilesPage`, `ToolProgressLine`, `Composer`, `SessionList`,
`CommandPalette`, `ModelPicker`, `ComposerMetadata`, `UserMessageRail`,
`PromptQueue`, `AppearancePanel`, `CopyButton`, `ui/` primitives, plus the
managed-file listing parser and path/size helpers). This app
keeps only its transport types (`ClientConfig`, `Identity`, the hello handshake), its screens (`App`, `Transcript`, `SessionWorkspace`, settings, sidebar, `bridge`, `chatModelAdapter`, `generativeUi.tsx`), its
workspace-retention and scroll/rail hooks, and its theme stylesheet.

The dependency is pinned to a full commit and never to a branch. Bump it with:

```bash
npm install git+https://github.com/Dima-Migunov/hermes-app-common.git#<full commit id>
```

then run `npm test` and `npm run build` inside `hermes-ygg-builder`.
`styles.css` scans the installed package through its `@source` line, and
`main.tsx` hands the highlight.js stylesheet URLs to
`registerHighlightStyles`.

## Protocol

Protocol 1 uses one TCP connection per prompt, newline-delimited JSON frames,
and a 64 KiB line cap:

1. Server: `{"type":"challenge","protocol":1,"nonce":"<64 hex>"}`
2. Client signs `hermes-ygg-hello/1 <nonce> <pubkey>` with its Ed25519 key and
   sends `hello` with `protocol`, `pubkey`, `nonce`, `sig`, `features`.
3. Server answers `hello`.
4. Client sends one `prompt` with `session_id` and `text`.
5. Server sends `start`, zero or more `delta`, then `done` or `error`.

The full exchange and error table are in [docs/protocol.md](docs/protocol.md).

## Managed files

The client hello lists `managed-files`. When the server's signed hello
advertises it too, each managed-files operation opens a dedicated TCP
connection, completes the challenge/signed hello, and sends one newline-
delimited JSON request frame capped at 64 KiB:

```json
{"type":"files_list","path":"/home/operator"}
{"type":"files_read","path":"/home/operator/report.txt"}
{"type":"files_upload","path":"/home/operator/report.txt","size":11}
{"type":"files_mkdir","path":"/home/operator/new/nested"}
{"type":"files_delete","path":"/home/operator/old","recursive":true}
```

Responses are validated: `files_list` frames are capped at 256 KiB and 1000
entries with ordered `roots` metadata (`Home` and `Served files`) and malformed
entries/roots dropped; `files_read_start` carries `path`, `name`, `size`, and
`mime_type` followed by exactly `size` raw bytes in at most 256 KiB chunks;
`files_upload_ready` precedes exactly `size` raw bytes and the `files_upload`
entry result; `files_mkdir` returns the created entry and `files_delete`
confirms deletion. Files are capped at 100 MiB, paths at 4096 UTF-8 bytes, and
transfers use a 30-second idle timeout. Stable error values
(`managed_files_unavailable`, `invalid_path`, `path_forbidden`, `not_found`,
`not_a_file`, `not_a_directory`, `conflict`, `directory_not_empty`,
`file_too_large`, `io_error`) map to path-free messages, as do the generic
protocol values (`unauthorized`, `timeout`, `rate_limited`, `invalid_prompt`,
`prompt_too_large`, `internal_error`). A server that does not advertise
`managed-files` gets no request and the Files view shows "File management is
not supported by this server."

The bridge exposes `files_list`, `files_create_directory`, `files_delete`,
`files_download`, `files_upload_begin`, `files_upload_chunk`,
`files_upload_finish`, and `files_upload_cancel`. Paths are non-empty, at most
4096 bytes, and NUL-free; upload chunks are canonical base64 of at most 1 MiB
decoded; upload session ids are unguessable UUIDs rejected after finish,
cancel, error, or disconnect; uploads total at most 100 MiB. At most 4
concurrent upload sessions are kept (the oldest is evicted above that) and idle
sessions expire after 120 seconds. Downloads validate the remote exchange
before creating local directories, then stream through Rust into the platform
Downloads directory (falling back to `<app data>/downloads` when unavailable or
unwritable) into a sibling `.part` file with exact-size verification, fsync,
and atomic rename under a sanitized unique portable name, returning only the
saved absolute path. The renderer never receives file bytes for a managed
download. The Files view is provided by the shared `FilesPage` with a
sequential 1 MiB chunk bridge port; opening it closes the compact drawer,
focuses the heading, preserves the chat workspace and composer, and Back
returns focus to the Files sidebar action.

## Data and security

Runtime data stays in the Tauri application data directory, never in the
repository:

| File | Mode | Contents |
| --- | --- | --- |
| `ygg.key` | `0600` | Ed25519 key used for the node and signed hello |
| `ygg.conf` | `0600` | static `yggstack` config |
| `config.json` | `0600` | saved ticket |
| `sessions/<id>.json` | `0600` | chat history |

Writes are atomic, symlinked or group/world-readable private files are refused,
and a corrupt key is never replaced silently. The renderer never receives key
material or network objects. The bundled sidecar is verified against its pinned
SHA-256 before every spawn; macOS release builds verify the app bundle's code
signature instead. See [docs/data.md](docs/data.md) and
[docs/security.md](docs/security.md).

## Release

Versions come from `package.json`. After a bump:

```bash
npm run tauri:sync
npm run tauri:check
```

Push the version bump to `main`; the release workflow publishes the matching
`v<version>` release automatically unless that tag or release already exists.
A `v<version>` tag can still be pushed explicitly; a mismatch fails before
packaging. A release publishes the six desktop installers, `SHA256SUMS.txt`,
the Yggdrasil license, and the sidecar source notice. See
[docs/release.md](docs/release.md).

## Troubleshooting

| Symptom | Fix |
| --- | --- |
| `unauthorized` | Copy the client public key from Settings and run `/ygg_allow <key>` on the Hermes host. |
| Ticket rejected as mismatched | Copy the ticket from `/ygg_info` again; the address must derive from its key. |
| Status stays disconnected | Check that a ticket is saved and that the Hermes channel is running. |
| `The bundled yggstack executable is missing` | Reinstall the app; do not run from a partial build. |
| Timeout | The server may be offline or unreachable over Yggdrasil; retry, then check `/ygg_info`. |
| `session_busy` after stopping | The client retries transparently for about 6 seconds while the server cancels the stopped turn and briefly reserves the session slot; the local lock is already free. The error appears only if the server stays busy past the retry window; send the prompt again shortly. |
| Corrupt key error | Restore `ygg.key` from backup, or remove it deliberately to create a new identity and allowlist the new key. |

## License

The application is MIT licensed. The bundled Yggdrasil sidecar is LGPL-3.0;
see [sidecar/LICENSE-yggdrasil.txt](sidecar/LICENSE-yggdrasil.txt) and
[sidecar/NOTICE.txt](sidecar/NOTICE.txt).
