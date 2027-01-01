# Goliath Native Messaging Host (`goliath-native-host`)

Small, dependency-light Rust binary that bridges the Goliath browser extensions
(Chrome / Firefox native messaging) to the Goliath Download Manager desktop app
over its loopback HTTP bridge.

- **Crate / binary:** `goliath-native-host` → `goliath-native-host.exe` (version `1.2.0`)
- **Dependencies:** `serde` + `serde_json` only (HTTP is hand-rolled over `std::net::TcpStream`)
- **Console subsystem:** default (deliberately **no** `#![windows_subsystem = "windows"]`; Chrome hides it when launched by the browser)
- **Platforms:** Windows first; compiles for macOS and Linux

## Protocol

Native messaging framing on stdin/stdout: 4-byte little-endian length followed
by UTF-8 JSON. stdout carries **only** response frames; all diagnostics go to
stderr.

Request from the extension:

```json
{ "id": "req-1", "type": "ping" | "download" | "suggest", "payload": { } }
```

The whole object is forwarded verbatim (including unknown `type`s and any
extra fields) as the body of `POST http://127.0.0.1:<port>/v1/bridge` with
`Authorization: Bearer <token>`. The bridge's JSON response is returned as the
native message response with `id` forced to the request's `id`:

```json
{ "id": "req-1", "ok": true, "data": { } }
{ "id": "req-1", "ok": false, "error": "capture_disabled" }
```

Host-level errors:

| `error` | Meaning |
|---|---|
| `app_unavailable` | Bridge unreachable (missing/invalid `bridge.json`, refused, non-200/401, malformed response) and the app could not be launched/connected within the wait window. Also returned when no app executable is found. |
| `invalid_message` | Frame was not valid UTF-8 JSON, not a JSON object, empty, or exceeded the 4 MiB request limit. Invalid JSON frames get an error response and the loop continues; an oversized frame gets one error response with `id: null` and the host exits (stream is out of sync). |
| `invalid_response` | Defensive: the app answered with something that was not a JSON object with a boolean `ok`. In practice this is treated as a malformed bridge response and becomes `app_unavailable`. |

Framing limits: incoming frames up to 4 MiB (`MAX_FRAME_SIZE`, the browser's
host-bound limit). Truncated frames, EOF mid-frame, and I/O errors terminate the
loop gracefully with exit code 0.

## Data directory and `bridge.json`

| OS | Data directory |
|---|---|
| Windows | `%APPDATA%\GoliathDownloadManager` (falls back to `%USERPROFILE%\AppData\Roaming\GoliathDownloadManager`) |
| macOS | `~/Library/Application Support/GoliathDownloadManager` |
| Linux | `$XDG_DATA_HOME/GoliathDownloadManager` (absolute path only) or `~/.local/share/GoliathDownloadManager` |

`bridge.json` (written atomically by the app):

```json
{ "port": 47123, "token": "<hex>", "pid": 1234, "version": "1.0.0", "app": "goliath" }
```

The host validates `port` (1–65535), `token` (non-empty ASCII graphic
characters only, max 4 KiB, rejects CR/LF header injection) and a 64 KiB file
size cap. `pid`, `version`, `app` are optional and ignored.

## Forwarding and app launch

For every message (including `ping` and unknown types):

1. Read `bridge.json` and `POST /v1/bridge` (connect timeout 3 s, read/write 30 s,
   response body cap 16 MiB; supports `Content-Length`, chunked and
   close-delimited responses).
2. If that fails for **any** reason — missing/invalid file, connection refused,
   non-200 status (including 401 from a stale token), malformed/oversized
   response, I/O error or timeout — launch the app detached:
   1. `%GOLIATH_APP_EXE%` if set and an existing file,
   2. `goliath-download-manager.exe` next to the native host executable,
   3. `goliath-download-manager.exe` in the parent directory.
   On macOS/Linux the extension-less `goliath-download-manager` is tried first.
3. Poll `bridge.json` + `GET /v1/health` (HTTP 200 with `{"ok": true}`) every
   150 ms for up to 15 s. A pre-existing `bridge.json` whose health check
   succeeds is accepted, so a duplicate launch never blocks the message and the
   app's single-instance logic decides what happens to the extra process.
4. Retry the forward **once**. If it still fails, reply
   `{ "id": <id>, "ok": false, "error": "app_unavailable" }`.

If no app executable exists, the host returns `app_unavailable` immediately
instead of waiting 15 s. With a launched app that never opens its bridge, the
wait is bounded by the 15 s window. A soft 20 s overall budget per message is
enforced by shortening the post-launch wait when the initial attempt already
used part of it (the last ~4.75 s is reserved for a health probe in flight plus
the retry's connect timeout). The launched process gets null
stdin/stdout/stderr, starts in its own directory, and on Windows is created
with `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP` (plus
`CREATE_BREAKAWAY_FROM_JOB` when the current job permits it) so it survives the
browser closing the host.

Nothing sensitive is logged: log lines carry only generic reasons/error codes,
never tokens, cookies, URLs or message payloads.

## Build & test

```sh
cargo test  --manifest-path native-host/Cargo.toml
cargo build --release --manifest-path native-host/Cargo.toml
```

Output binary: `native-host/target/release/goliath-native-host.exe`
(~0.3 MB with LTO, `opt-level = "z"`, `panic = "abort"`, symbols stripped).

`scripts/prepare-sidecar.mjs` (release agent) copies it to
`src-tauri/binaries/goliath-native-host-<target-triple>.exe` for Tauri
bundling.

## Source layout

| File | Responsibility |
|---|---|
| `src/main.rs` | Entry point: wires stdin/stdout to the loop, stderr logger, `Host::from_env()`. |
| `src/frame.rs` | Length-prefixed framing, `read_frame`/`write_frame`, `run_loop`, error frames. |
| `src/http.rs` | Minimal blocking HTTP/1.1 client (connect/read/write timeouts, header validation, chunked/CL/EOF bodies, 1xx skip). |
| `src/bridge.rs` | Data-dir resolution, `bridge.json` parsing/validation, health probe, `forward_request`. |
| `src/host.rs` | `Host::dispatch`: forward → launch (env/sibling/parent) → poll health → retry once; executable discovery and detached spawn. |
| `src/test_support.rs` | `cfg(test)` mock TCP/HTTP server and temp-dir helpers. |
| `tests/cli.rs` | End-to-end tests that spawn the compiled binary and talk to it over real stdin/stdout pipes. |

## Tests

`cargo test --manifest-path native-host/Cargo.toml` runs 57 unit tests plus 3
end-to-end CLI tests (60 total).

Unit tests cover:

- **Framing:** LE length prefixes, multiple frames in one stream, clean EOF,
  zero-length frames, truncated prefix/payload, exact limit vs. limit+1, no
  allocation/consumption for oversized frames, Unicode payloads, invalid
  JSON/UTF-8/non-object payloads keep the loop alive, oversized frame closes
  after one error response, closed output pipe, reader I/O errors.
- **Config:** data-dir resolution for Windows/macOS/Linux (including
  `USERPROFILE` fallback, relative/empty `XDG_DATA_HOME`), `bridge.json`
  accept/reject matrix, file size cap, missing/oversized files.
- **HTTP:** `Content-Length` (including early return without waiting for
  close), chunked split across packets with extensions/trailers, chunked
  precedence over `Content-Length`, close-delimited bodies, interim
  `100 Continue`, non-200 statuses, connection refused, header-injection
  rejection, malformed responses, oversized bodies.
- **Forwarding:** request bytes, bearer header, verbatim body, unknown types,
  response validation, 401 handling.
- **Dispatch:** direct forward, id forcing, launch + poll + single retry (fast
  and slow app startup), stale `bridge.json` replaced by launch, persistent 401
  retrying exactly once, timeout bound and 20 s budget clamping, launch
  outcomes (`NotFound`, `SpawnFailed`), logs free of tokens/cookies/URLs,
  candidate order (`GOLIATH_APP_EXE` → sibling → parent).

End-to-end CLI tests (`tests/cli.rs`) spawn the real binary with redirected
`APPDATA`/`XDG_DATA_HOME`/`HOME` and a loopback mock bridge and verify:
multi-message forwarding over stdin/stdout (ping/download/suggest/unknown),
id forcing, invalid JSON/UTF-8 frames get `invalid_message` without ending the
loop, clean exit on empty or truncated stdin, no secrets in stdout/stderr, and
the immediate `app_unavailable` path when the bridge is missing.

A separate manual smoke test of the release binary against a mock Node HTTP
bridge (not part of the repository) additionally verified chunked bridge
replies and a real detached app launch from a stale `bridge.json`.
