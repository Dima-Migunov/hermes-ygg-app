# Security model

## Renderer isolation

- The webview runs with `withGlobalTauri: false` and a production CSP. It has no
  Node integration, filesystem access, key material, sidecar handle, or TCP
  socket.
- The only bridge is the frozen `IpcApi` in `src/shared/ipc.ts`, backed by thirteen
  Tauri commands in `src-tauri/src/commands.rs`.

## Commands

| Command | Purpose |
| --- | --- |
| `identity_get` | client address and public key |
| `config_get` | saved ticket |
| `config_save` | validate and save a ticket; restart the mapping |
| `connection_status` | current state |
| `connection_connect` | start the sidecar with the saved ticket |
| `connection_disconnect` | stop the sidecar |
| `sessions_list` | chat list |
| `sessions_create` | new chat |
| `sessions_activate` | select a chat |
| `sessions_get` | load one chat |
| `prompt_send` | send one prompt |
| `models_catalog` | bounded model catalog for a session |
| `model_select` | run a hidden `/model` switch prompt |

Every command checks `window.label() == "main"` before acting. Payloads are
typed with `deny_unknown_fields`, length-bounded, and validated before any
state change. There is no generic invoke, shell, filesystem, HTTP, or clipboard
command; the renderer copies with `navigator.clipboard.writeText`.

## Trust boundaries

- Yggdrasil is untrusted. The server is authenticated by the ticket: the address
  must be derivable from the 64-character public key. The client then answers a
  server nonce with its own Ed25519 signature, and the operator authorizes that
  public key with `/ygg_allow`.
- `yggstack` runs userspace, as the current user, with a bundled static config
  and no admin listener.
- The bundled executable is verified before every spawn (SHA-256, or the macOS
  code signature where signing rewrites the bytes). Refusal is fail-closed.
- Keys, config, and chat sessions are owner-only files written atomically. A
  corrupt key is never replaced silently.
- No message content is logged.

## Release

Installers carry the pinned `yggstack`, the LGPL-3.0 license text, and a source
notice. `SHA256SUMS.txt` covers every installer and the sidecar digests.
