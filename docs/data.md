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
| `sessions/<id>.json` | `0600` | `{id, title, customTitle, createdAt, updatedAt, promptHistory[], messages[]}` |
| `sessions/index.json` | `0600` | `{version, activeSessionId, sessions[]}` |
| `sessions/attachments/<id>/<attachment>.bin` | `0600` | attachment bytes for that session |
| `downloads/<file-id>-<name>` | `0600` | one downloaded file per offered id |

## Downloads

An offer is valid only for the connection that received it, so the download
registry is in memory for one run: after a restart it is empty and the
assistant must offer the file again. Files land in `downloads/`, named
`<file-id>-<name>`.

Each transfer attempt owns its output through a generation counter. The
transfer layer never deletes the destination itself; it calls the manager,
which removes the file only while the record still belongs to that attempt.
A paused, cancelled, timed-out or superseded attempt therefore cannot delete or
truncate the file a newer attempt completed — including an attempt that ends
after the newer one already wrote the file.

A re-offer of a known id replaces the record when the new offer differs and the
record is idle, so a server that reuses an id for a different file makes the
file downloadable again; the file saved for the replaced offer is removed,
including one that had already completed, so the next attempt starts from zero
instead of resuming past a smaller new size. An identical repeat offer keeps the
existing state, and an active (downloading or queued) record is never replaced.
The registry keeps at most 200 records for the run: above that, the oldest
deleted or cancelled records are dropped when a new offer arrives, while
complete, failed and active records are never evicted.


## Rules

- Writes are atomic: a temporary file in the same directory is flushed, synced,
  and renamed over the destination.
- A symlinked or group/world-readable private file is refused.
- `ygg.key` is never overwritten. A corrupt key reports an identity error and
  asks the user to restore or deliberately remove it.
- `sessions/<id>.json` ids match `^(?!.*\.\.)[A-Za-z0-9_.-]{1,128}$`. A file that
  cannot be read is skipped with a warning and left untouched.
- The previous release's `sessions/<id>.json` shape loads unchanged; the index
  is derived lazily and rewritten after the first successful read. A corrupt
  index is preserved and reported, never overwritten on load.
- History JSON (documents and the index) is written compact, without
  indentation, to keep the per-frame rewrite cheap. The reader is
  whitespace-insensitive, so a pretty-printed file from an earlier build loads
  unchanged; the bytes change, the JSON value does not.
- `promptHistory` keeps at most 100 unique recent prompts per session.
- Attachment ids match `[A-Za-z0-9_-]{1,64}`; bytes are capped at 10 MiB each.
  Deleting a session removes its attachment directory.
- A message saved as `streaming` is shown as `interrupted` after a restart.
- Prompt text, response text, and key material never appear in logs.

Deleting `ygg.key` intentionally creates a new identity; the operator must
allowlist the new public key.
