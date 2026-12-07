# Protocol

The wire contract is `hermes-ygg-channel` protocol 1. The channel README is the
authority; this document mirrors the client side.

## Framing

One TCP connection per prompt. Frames are UTF-8 JSON objects, one per line,
compact, terminated by `\n`. A line longer than 64 KiB fails the exchange with
`prompt_too_large`. Unknown JSON fields are ignored; unknown frame types are
rejected.

## Exchange

1. The server sends a challenge:

   ```json
   {"type":"challenge","protocol":1,"nonce":"<64 hex>"}
   ```

2. The client signs the ASCII bytes `hermes-ygg-hello/1 <nonce> <pubkey>` with
   its persisted Ed25519 key and answers:

   ```json
   {"type":"hello","protocol":1,"pubkey":"<64 hex>","nonce":"<same>","sig":"<128 hex>","features":[]}
   ```

3. The server accepts on the same connection:

   ```json
   {"type":"hello","protocol":1,"features":["models"]}
   ```

   `features` lists optional capabilities. `models` means the server can answer
   a model catalog request.

4. Optionally, the client requests the model catalog before its prompt:

   ```json
   {"type":"models","session_id":"default"}
   ```

   ```json
   {"type":"models","providers":[{"slug":"openai","name":"OpenAI","models":["gpt-5.1"],"total_models":1,"is_current":true}],"current_model":"gpt-5.1","current_provider":"openai"}
   ```

   The frame is capped at 64 KiB, invalid rows are dropped, and models are
   trimmed until it fits. Model selection uses an ordinary prompt:
   `/model <model> --provider <slug>`.

5. The client sends exactly one prompt:

   ```json
   {"type":"prompt","session_id":"default","text":"hello"}
   ```

5. The server replies with one `start`, zero or more `delta`, and one terminal
   `done` or `error`:

   ```json
   {"type":"start","session_id":"default"}
   {"type":"delta","content":"Hello"}
   {"type":"delta","content":" there"}
   {"type":"done"}
   ```

Delta content is append-only. Each delta carries at most 16 KiB. The server
closes the connection after the terminal frame.

`session_id` matches `^(?!.*\.\.)[A-Za-z0-9_.-]{1,128}$`; the client uses its
local session id.

## Deadlines

- 30 s for connect, challenge/hello, and the prompt write.
- 660 s for the whole turn (server default 600 s plus grace).
- No per-frame idle timeout: tool calls may pause generation.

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
| anything else | Generic server error |

## Client rules

- Exactly one prompt in flight per app; the composer is disabled.
- Closing the connection cancels the turn. This version has no cancel command.
- A response frame is accepted only after `start`; a second `start`, a missing
  terminal frame, or an oversized line aborts the turn.
- The client verifies the server address against the ticket key before dialing;
  Yggdrasil itself encrypts transport between nodes.
