# Protocol

The wire contract is `hermes-ygg-channel` protocol 1. The channel README is the
authority; this document mirrors the client side.

## Framing

One TCP connection per operation. Frames are UTF-8 JSON objects, one per line,
compact, terminated by `\n`. The base line cap is 64 KiB. When both peers
negotiate `ui-control`, `tool`, `tool_wait`, `tool_result`, and `ui_response`
lines may reach 256 KiB; ordinary tool frames stay at 16 KiB. Unknown JSON
fields are ignored; unknown frame types are ignored.

## Handshake

1. The server sends a challenge:

   ```json
   {"type":"challenge","protocol":1,"nonce":"<64 hex>"}
   ```

2. The client signs the ASCII bytes `hermes-ygg-hello/1 <nonce> <pubkey>` with
   its persisted Ed25519 key and answers:

   ```json
   {"type":"hello","protocol":1,"pubkey":"<64 hex>","nonce":"<same>","sig":"<128 hex>","features":["models","commands","attachments","generative-ui","ui-control","session-delete","file-transfer"]}
   ```

3. The server accepts on the same connection:

   ```json
   {"type":"hello","protocol":1,"features":["models","commands"]}
   ```

   A feature is active only when both sides list it. The client measures this
   signed-hello round trip and reports it as the connection RTT.

## Prompt turn

The client sends exactly one prompt per connection:

```json
{"type":"prompt","session_id":"default","text":"hello"}
```

With `attachments` negotiated, the prompt declares metadata first, then the
client streams `attachment` chunks of at most 36 KiB decoded:

```json
{"type":"prompt","session_id":"default","text":"look","attachments":[{"id":"a1","name":"notes.txt","mime":"text/plain","size":5}]}
{"type":"attachment","id":"a1","data":"aGVsbG8="}
```

Limits: 10 files, 10 MiB each, 25 MiB total. The server never submits a partial
prompt.

The server replies with one `start`, zero or more `delta`, optional `tool`,
`tool_wait`, `tool_result`, and `file_ref` frames, and one terminal `done` or
`error`:

```json
{"type":"start","session_id":"default"}
{"type":"tool","id":"c1","name":"search","arguments":{"q":"x"},"truncated":false,"mode":"present","title":"Search","request_id":"ui-1"}
{"type":"tool_wait","request_id":"ui-1","tool_call_id":"c1","mode":"prompt_user"}
{"type":"tool_result","request_id":"ui-1","tool_call_id":"c1","mode":"prompt_user"}
{"type":"file_ref","id":"f1","name":"report.pdf","mime":"application/pdf","size":1234,"sha256":"<64 hex>"}
{"type":"delta","content":"Hello"}
{"type":"done","metadata":{"schema":1,"generated_at":"...","latency_ms":42}}
```

Delta content is append-only. A response frame is accepted only after `start`.
The server closes the connection after the terminal frame.

The client answers a UI request on the same prompt connection:

```json
{"type":"ui_response","request_id":"ui-1","tool_call_id":"c1","response_type":"answer","payload":{"value":"yes"}}
```

`response_type` is `answer` or `spec_validation`. Payloads are bounded to
256 KiB.

## Catalogs

A catalog request uses a dedicated connection after the handshake. The server
must advertise the feature.

```json
{"type":"models","session_id":"default"}
{"type":"models","providers":[{"slug":"openai","name":"OpenAI","models":["gpt-5.1"],"total_models":1,"is_current":true}],"current_model":"gpt-5.1","current_provider":"openai"}
```

```json
{"type":"commands","session_id":"default"}
{"type":"commands","commands":[{"name":"model","description":"Switch model","category":"Core","argument_mode":"text","args_hint":"<model>","aliases":[],"subcommands":[]}]}
```

Invalid rows are dropped and oversized catalogs are trimmed. Model selection
uses an ordinary prompt: `/model <model> --provider <slug>`.

## Session deletion

With `session-delete`, a dedicated connection sends:

```json
{"type":"delete_session","session_id":"default"}
{"type":"delete_session","session_id":"default","deleted":true}
```

`deleted:false` means the agent session was already absent. The client deletes
its local copy either way; an unreachable or unsupported server reports a
local-only deletion.

## File downloads

A `file_ref` offer is only valid for the client connection that received it.
On download, the client opens a dedicated connection, completes the handshake,
and requests bytes from an offset:

```json
{"type":"file_get","file_id":"f1","offset":0}
{"type":"file_data","file_id":"f1","offset":0,"data":"<base64>","eof":false}
```

Chunks are at most 36 KiB decoded. The server honors the offset so a partial
file resumes. The client verifies the declared size, the optional SHA-256, and
the 256 GiB cap, and keeps at most two transfers running. A stalled transfer
fails after 30 s.

When `file-transfer-binary` is negotiated (both sides list it), the server
instead answers on the dedicated connection with one header line followed by
exactly `remaining` raw bytes and then closes:

```json
{"type":"file_data_start","file_id":"f1","offset":0,"size":1234,"remaining":1234}
```

Refusals stay pre-payload `file_unavailable` error frames. A connection that
ends early is resumed by re-sending the current local length as `offset`.
Every offer now carries a SHA-256 digest computed at any size; the client
verifies the assembled file in both modes.

## Deadlines

- 30 s for connect, challenge/hello, and each initial write.
- 660 s for the whole prompt turn (server default 600 s plus grace).
- 30 s idle timeout per download chunk.

## Error values

| Value | User-visible behavior |
| --- | --- |
| `invalid_prompt` | Ask for a non-empty prompt |
| `protocol_unsupported` | Compatibility error |
| `prompt_too_large` | Ask for a shorter prompt |
| `unauthorized` | Show the `/ygg_allow` hint |
| `rate_limited` | Ask the user to wait |
| `too_many_connections` | Ask the user to retry shortly |
| `session_busy` | Ask the user to wait for the current turn |
| `response_too_large` | Report the server size limit |
| `timeout` | Report the server timeout |
| `internal_error` | Report a server error |
| `command_catalog_unavailable` | Hide the slash-command menu |
| `invalid_attachment` | Reject the attachment before sending |
| `attachment_too_large` | Reject an oversized attachment |
| `attachment_rejected` | Report the server rejected the upload |
| `file_unavailable` | Mark the download failed; ask for a new offer |
| `session_delete_unavailable` | Delete locally and report the difference |
| anything else | Generic server error |

## Client rules

- Exactly one prompt in flight per app; the composer is disabled.
- Stopping aborts the turn by closing the connection and suppresses late
  frames; a new prompt can start immediately.
- A response frame is accepted only after `start`; a second `start`, a missing
  terminal frame, or an oversized line aborts the turn.
- The client verifies the server address against the ticket key before dialing;
  Yggdrasil itself encrypts transport between nodes.
