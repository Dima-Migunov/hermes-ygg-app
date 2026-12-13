# Development

## Container

All builds and tests run in the project container. The host only needs Docker
and a checkout.

```bash
docker build -t hermes-ygg-builder container
mkdir -p .cache/home .cache/cargo .cache/target
docker run --rm --cpus=6 -v "$PWD:/work" -w /work --user "$(id -u):$(id -g)" \
  -e HOME=/work/.cache/home -e CARGO_HOME=/work/.cache/cargo \
  -e CARGO_TARGET_DIR=/work/.cache/target \
  hermes-ygg-builder npm ci
```

Add the same `docker run` arguments to every command below. `--cpus=6` is not
optional: without it the container sees every host core and a full suite can
drive the CPU to 100 °C.

The exact invocation this repository is developed and tested with:

```bash
docker run --rm --cpus=6 \
  -v "$PWD:/work" -w /work --user "$(id -u):$(id -g)" \
  -e HOME=/work/.cache/home \
  -e CARGO_HOME=/work/.cache/cargo \
  -e CARGO_TARGET_DIR=/work/.cache/target \
  hermes-ygg-builder <command>
```

Substitute `<command>` with one row of the table below, for example
`npm run typecheck`. Run one suite at a time; never two containers at once.

## Commands

| Task | Command |
| --- | --- |
| Install JS dependencies | `npm ci` |
| Typecheck renderer | `npm run typecheck` |
| All JS tests | `npm test` |
| One renderer test | `npx vitest run tests/renderer/<file>.test.tsx` |
| Build renderer | `npm run build` |
| Fetch the pinned sidecar | `node scripts/fetch-yggstack.mjs` |
| Rust tests | `cargo test --manifest-path src-tauri/Cargo.toml --features stub` |
| Rust lint | `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --features stub -- -D warnings` |
| Rust format | `cargo fmt --manifest-path src-tauri/Cargo.toml --check` |
| Version consistency | `npm run tauri:check` |
| Platform installers | `npm run package` |

`npm test` runs two Vitest projects: renderer tests in `tests/renderer/`
(jsdom) and release/tooling tests in `tests/release/` (node).

CI order is `tauri:check` → `typecheck` → `npm test` → `cargo test` →
`clippy` → `fmt`.

## First run

`npm run build` writes `out/renderer/`, which Tauri embeds. Then:

```bash
node scripts/fetch-yggstack.mjs
npm run tauri -- dev
```

The app needs a server ticket from `/ygg_info` on the Hermes host. The client
public key in Settings must be allowed with `/ygg_allow <public key>` before the
first prompt.

## Layout

- `src/renderer/` — React 19 renderer. It has no filesystem, key, or network
  access.
- `src/shared/` — the frozen `IpcApi` and renderer-facing types.
- `src-tauri/src/` — native backend: identity, ticket, protocol client,
  sidecar lifecycle, storage, Tauri bridge.
- `sidecar/` — pinned `yggstack` manifest, peer snapshot, and license.
- `scripts/` — sidecar fetch, packaging, release assembly.
- `tests/renderer/`, `tests/release/`, `src-tauri/tests/` — test locations.
