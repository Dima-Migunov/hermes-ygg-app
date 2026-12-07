# Data layout

Runtime data lives in the Tauri application data directory, never in the
repository:

| Platform | Directory |
| --- | --- |
| Linux | `~/.local/share/com.number0.hermes-ygg-app/` |
| macOS | `~/Library/Application Support/com.number0.hermes-ygg-app/` |
| Windows | `%APPDATA%\com.number0.hermes-ygg-app\` |

The directory is created with mode `0700`.

| File | Mode | Contents |
| --- | --- | --- |
| `ygg.key` | `0600` | 128-character hex Ed25519 key (seed + public key) |
| `ygg.conf` | `0600` | static `yggstack` config with the key, peers, `AdminListen: none` |
| `config.json` | `0600` | `{"ticket": "ygg://..."}` or `{"ticket": null}` |
| `sessions/<id>.json` | `0600` | `{id, title, createdAt, updatedAt, messages[]}` |

## Rules

- Writes are atomic: a temporary file in the same directory is flushed, synced,
  and renamed over the destination.
- A symlinked or group/world-readable private file is refused.
- `ygg.key` is never overwritten. A corrupt key reports an identity error and
  asks the user to restore or deliberately remove it.
- `sessions/<id>.json` ids match `^(?!.*\.\.)[A-Za-z0-9_.-]{1,128}$`. A file that
  cannot be read is skipped with a warning and left untouched.
- A message saved as `streaming` is shown as `interrupted` after a restart.
- Prompt text, response text, and key material never appear in logs.

Deleting `ygg.key` intentionally creates a new identity; the operator must
allowlist the new public key.
