# Security model

## Renderer isolation

- The webview runs with `withGlobalTauri: false` and a production CSP. It has no
  Node integration, filesystem access, key material, sidecar handle, or TCP
  socket.
- The only bridge is the frozen `IpcApi` in `src/shared/ipc.ts`, backed by the
  Tauri commands in `src-tauri/src/commands.rs`.

## Commands

| Command | Purpose |
| --- | --- |
| `identity_get` | client address and public key |
| `config_get` / `config_save` | read or save the ticket; restart the mapping |
| `connection_status` / `connection_connect` / `connection_disconnect` | sidecar lifecycle |
| `sessions_list` / `sessions_create` / `sessions_activate` / `sessions_get` / `sessions_get_active` | chat history |
| `prompt_history` | bounded prompt recall for the active chat |
| `sessions_rename` / `sessions_delete` | chat actions; agent deletion first when supported |
| `prompt_send` / `prompt_cancel` / `prompt_respond` | one turn, stop, correlated UI answer |
| `clipboard_write` / `clipboard_read_image` | bounded text and PNG clipboard access |
| `attachment_supported` / `attachment_read` | negotiated attachment support and preview bytes |
| `commands_catalog` / `models_catalog` / `model_select` | server catalogs and model switch |
| `downloads_list` / `download_start` / `download_pause` / `download_resume` / `download_cancel` / `download_delete` / `download_open` / `download_save_as` / `download_preview` | offered file downloads |
| `notices_get` | startup warnings |
| `updater_check` / `updater_install` / `updater_restart` / `updater_open_release_page` | signed in-place updates |

Every command checks `window.label() == "main"` before acting. Payloads are
typed with `deny_unknown_fields`, length-bounded, and validated before any
state change. There is no generic invoke, shell, filesystem, HTTP, or URL
command. Clipboard, dialog, opener, and updater plugins are called only from
Rust; the webview never receives them.

## Limits

- Prompt text: 200,000 characters.
- Attachments: 10 files, 10 MiB each, 25 MiB total, ids `[A-Za-z0-9_-]{1,64}`.
- UI response payload: 256 KiB, and only when `ui-control` is negotiated.
- Download offers: 256 GiB, verified against the declared size and optional
  SHA-256. At most two transfers run; a stalled transfer fails after 30 s.
- Clipboard text: 1,000,000 characters; clipboard images are encoded as PNG.
- File-open and Save As use native dialogs. Executables and installers are
  never opened directly; the user can reveal them in the folder instead.

## Trust boundaries

- Yggdrasil is untrusted. The server is authenticated by the ticket: the address
  must be derivable from the 64-character public key. The client then answers a
  server nonce with its own Ed25519 signature, and the operator authorizes that
  public key with `/ygg_allow`.
- `yggstack` runs userspace, as the current user, with a bundled static config
  and no admin listener.
- The bundled executable is verified before every spawn (SHA-256, or the macOS
  code signature where signing rewrites the bytes). Refusal is fail-closed.
- Keys, config, chat sessions, attachments, and downloads are owner-only files.
  A corrupt key is never replaced silently.
- No message content is logged.

## Release

Installers carry the pinned `yggstack`, the LGPL-3.0 license text, and a source
notice. `SHA256SUMS.txt` covers every installer, updater artifact, and sidecar
digest. Desktop updates use a signed `latest.json`; the release workflow fails
before packaging when the updater key or password is missing.
