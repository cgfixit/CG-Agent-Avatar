# AGENTS.md

The single source of truth for every coding agent here: human maintainers,
**Claude Code** (CLI and web), and **OpenAI Codex** (CLI, IDE, cloud). Codex reads
it natively; Claude Code imports it from `CLAUDE.md`. Everything above the
tool-specific notes at the end applies to every agent.

## What this is

`cg-agent` (CG-Agent-MacOS-Avatar) is a macOS menu-bar "creature" companion written
in Rust. It targets Apple Silicon and macOS 14+. It is a **loopback-only client** of
an already-running [CG-Agent-Harness](https://github.com/cgfixit/CG-Agent-Harness)
and/or a local Ollama:
- It never starts Ollama or a bare Harness process; selecting Harness, or choosing
  Open Harness, launches or activates the installed desktop app through Launch
  Services.
- It never runs agent jobs or administers harness accounts.

User-facing behavior is in `README.md`, and the threat model is in `SECURITY.md`.

## Commands

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
./scripts/ci.sh                                   # full suite: only when explicitly requested locally
cargo test --locked --test source_contracts       # one integration test file
cargo test --locked some_test_name                # one test by name
cargo deny --locked check                         # advisories/licenses/sources; config in deny.toml
./scripts/check-macos.sh                          # Linux only: Clippy for aarch64-apple-darwin (needs clang)
./scripts/package-app.sh                          # macOS only: dist/CG-Agent-MacOS-Avatar.app (ad-hoc signed)
```

- Always pass `--locked`; CI rejects lockfile drift.
- `rust-toolchain.toml` pins Rust **1.88** (with rustfmt and Clippy). Use that
  toolchain's Clippy, not Homebrew's.
- CI tests stable Rust on Ubuntu and macOS, plus Rust 1.88 on macOS, and packages
  with 1.88. Every action is SHA-pinned. Audit tool versions and network needs are
  in `docs/BUILD.md`.
- The built `.app` is ad-hoc signed, not notarized, and never committed.

**Platform caveat.** The binary is macOS-only (`main()` exits 2 elsewhere). On
Linux, which includes Claude Code on the web and Codex cloud, `src/app.rs` and the
`NSWorkspace` path in `launch.rs` are compiled out of the host gate.
`./scripts/check-macos.sh` closes part of that gap: it runs Clippy with
`-D warnings` on every target for `aarch64-apple-darwin`, so the macOS-only code
(tests included) is type-checked, borrow-checked, and linted. Nothing is linked,
because there is no macOS SDK; it satisfies `ring`'s C build with clang and stub
headers, and those objects are unusable, so the script never builds or tests. It
therefore **cannot prove that an AppKit change links, runs, or behaves
correctly**, and the macOS unit tests do not run. Say so in any PR that touches
`app.rs`, and never claim macOS CI passed until it has.

## Local verification

- **Run the changed code.** Exercise the affected command, API, library path, or
  native UI with meaningful inputs; inspect output and side effects. Compilation
  or launch alone does not verify behavior.
- **Do not run full local test suites unless the user explicitly requests them.**
  Use only checks tied to the change. A focused test is appropriate when direct
  execution cannot cover a concrete risk; explain that reason. This rule takes
  precedence over broader local-suite instructions in repository skills.
- Prefer formatting, linting, type checks, and targeted builds where appropriate.
  On Linux, a change to `app.rs` or `launch.rs`'s macOS path also gets
  `./scripts/check-macos.sh`; report it as a macOS-target Clippy pass, not as
  macOS compilation or test results.
  For GitHub Actions changes, lint the workflows and inspect the scripts they
  invoke. Leave broad regression and platform coverage to GitHub Actions.
- Preserve and update relevant regression tests for hosted CI. Report direct
  execution, static checks, native UI verification, and hosted CI separately;
  skipped or unavailable checks are not passes.

## Architecture

The crate is `lib.rs` + `main.rs`; `main` just calls `app::run()` on macOS. Modules
are layered from pure, portable logic up to AppKit UI; put new code in the lowest
layer that can hold it.

**Layer 1: pure enforcement (portable, unit-tested anywhere)**
- **`origin.rs`**: `LoopbackOrigin` accepts only `127.0.0.1` / `[::1]`; `localhost`
  (which can resolve off-loopback), credentials, query, fragment, and extra path are
  rejected. It enforces a path allowlist on every URL it builds.
- **`paths.rs`**: the exhaustive Harness route allowlist:
  - `GET /`, `/api/status`, `/api/sessions`;
  - `POST /api/sessions`, `/api/chat`, `/api/auth/login`, `/api/auth/password`.

  It also holds a documented `FORBIDDEN` list (agent run/jobs/runs/schedules, MCP
  calls, config reload, model pull/select, chat cancel, attachments, and fetch
  confirmation, session clear, `web/*`, `memory/*`, structured-memory purge/gates, soul and soul
  proposals, keys, logout, users, bootstrap password) that tests keep unreachable.
  Every entry is an exact path from the harness's `REGISTERED_PATHS`.
- **`validate.rs`**: fail-closed outbound checks before any bytes leave the process:
  message ≤ 32,768 chars after trim with no NUL, and a session-ID charset and length
  limit; custom output instructions are limited to 2,048 characters with control
  characters rejected except tabs and newlines.
- **`csrf.rs`**: extracts the console CSRF token from `GET /` HTML, validates its
  charset and length, and redacts it in `Debug` so it never reaches logs.
- **`http.rs`**: bounded body reads (`MAX_BODY`, 1 MiB), shared by `client.rs`,
  `discover.rs`, and `ollama.rs`. `EventStream` reads a server-sent event stream
  under that cap and one deadline; both streamed backends read through it.

**Layer 2: backend I/O (blocking `reqwest`, no async runtime)**
- **`tls.rs`**: installs `ring` as the process-wide rustls crypto provider, once.
  `reqwest` runs with `rustls-no-provider` (the `rustls` feature would pull in
  `aws-lc-rs` and a C toolchain) and panics in `Client::build()` without one, so
  every builder in `client.rs`, `ollama.rs`, and `discover.rs` calls
  `tls::ensure_crypto_provider()` first.
- **`client.rs`**: the Harness `Client`. Guarded POSTs carry `X-CyClaw-CSRF`,
  never send `"loop"`, and refuse redirects; `chat_stream` reads `POST /api/chat`
  as server-sent events (same route, whole stream under `MAX_BODY` and the chat
  timeout, no partial reply on a broken stream); it handles login and self
  password-change for `auth.enabled: true` homes and pins a TLS home's leaf cert.
- **`home.rs`**: locates the harness home (default `~/.CGagentHarness`;
  `CGAGENTHARNESS_HOME` only as an absolute path with no `..`). It reads
  `harness.json` (port) and `tls/server.pem`, rejecting symlinks, files over 64 KiB,
  and world-writable files, and never reads `.env`.
- **`discover.rs`**: when the configured port (8790 by default) is silent, it finds
  the desktop sidecar's ephemeral port with argv-only
  `lsof -i4TCP@127.0.0.1 -sTCP:LISTEN` and a `GET /api/status` probe. It never scans
  a port range or touches the desktop focus socket, and skips Ollama's port
  (`OLLAMA_PORT`) and privileged ports. One pinned HTTPS client and one plain probe
  client are built per pass and re-pointed at each candidate (`Client::rebind`);
  every `reqwest` client owns a runtime thread, so never build one per port. A home
  with a pinned certificate never downgrades: `resolve_reachable` probes plain HTTP
  only when there is no `tls/server.pem`, whatever fallback the caller passes.
- **`ollama.rs`**: the Direct Ollama backend (the default).
  - It talks only to `127.0.0.1:11434`, with its own allowlist:
    `POST /v1/chat/completions`, `GET /api/tags`, and the daemon's
    `POST /api/experimental/web_search` / `web_fetch`.
  - The model tag is the constant `qwen3.8:27b-mlx`; `tags_ok` requires that
    exact tag, and a chat 404 with the tag absent becomes `ModelMissing`.
  - Each chat carries the bundled `resources/direct-ollama-system.md` as the
    system message with the selected output style, then the earlier exchanges
    `memory.rs` passes in (`chat_turn`), then the current message; no tools,
    and never an earlier lookup's results. It sends
    `reasoning_effort: "none"` and Qwen's non-thinking sampling (temperature 0.7,
    top_p 0.8, presence_penalty 1.5), since Ollama's OpenAI route would otherwise
    think at "medium" and sample at 1.0. An explicit lookup phrase adds one search
    or page read, run through the local daemon and passed as untrusted text.
  - `chat_stream` sets `stream: true` on the same route and reports the reply so
    far as it arrives (whole stream under `MAX_BODY` and the chat timeout, no
    partial reply on a stream that ends before `[DONE]`). `max_tokens` (4,096)
    keeps a full reply's event framing under the cap; a reply stopped there is
    kept with `display::with_length_note`.
- **`web_intent.rs`** (pure): recognizes an explicit web lookup and refuses
  private or credentialed links before any network call. A search needs command
  evidence: a venue plus `for` ("search the web for …"), a colon ("google: …"),
  or a polite prefix ("please look up …"); a bare "google …" / "look up …" /
  "search for …" becomes `Intent::Offer`, answered locally with the explicit
  phrasing. A read verb ("read", "summarize", …) needs an `http(s)` link within
  four words in the same clause. Queries are clipped to `MAX_QUERY_CHARS` (300).
- **`launch.rs`**: the one deliberate exception to "does not start the harness":
  it opens `CG Agent Harness.app` by bundle ID `com.cgfixit.agent-harness` via
  Launch Services, never by path, spawned process, or arguments.

**Layer 3: portable UI state (no AppKit)**
- **`settings.rs`**: validated output-style preferences, macOS window choices, and
  the chat shortcut preset (`Hotkey`, with its Carbon key code and modifiers).
  `app.rs` persists them with `NSUserDefaults`; each queued message captures its style.
- **`harness_setup.rs`**: typed Harness setup phases, advanced by a pinned loopback
  status response, login result, and required password change; generation checks
  discard results from earlier backend selections (`still_selected` is the check
  a streamed reply makes, on either backend). A cloud selection is ready only
  with its key and the account's consent (`model_status`); `describe` builds the
  panel label that marks a cloud model.
- **`draft.rs`**: `Unanswered`, the in-memory slot that carries an unanswered
  message from the chat worker back to the blank chat field, so Return retries
  it. A draft typed meanwhile always wins; the slot never persists or resends.
- **`memory.rs`**: `Memory`, Direct Ollama's follow-up context: the last
  finished exchanges (user message + the model's own text, no notes or web
  results), bounded at 6 exchanges / 16,000 chars, in memory only. An epoch
  from `recall` must match at `remember`, so **New Chat** or a backend switch
  during a reply drops it.
- **`recall.rs`**: `Recall`, the last 50 sent messages, which Up and Down step
  through in the chat field as in a shell; Down past the newest restores the
  draft, and an edited message is never replaced. It only fills the field; it
  never persists, logs, or sends.
- **`turn.rs`**: `Turns` numbers chat turns so **Stop** reaches only the reply in
  flight; the worker checks it in each stream callback and drops the
  connection (no cancel route).
- **`mood.rs`**: pure `Mood` derivation (Asleep/Idle/Thinking/Talking/Sick) from
  backend status and in-flight chat state.
- **`theme.rs`**: design tokens (layout, motion, color, type). `CLASSIC` is the
  default, and `FABLE_PROTOCOL` is selected with `CG_AGENT_THEME=fable-protocol`
  (or `fable`).
- **`display.rs`**: treats model output as untrusted text. It strips C0/ANSI and
  bidi controls, and caps the bubble at 400 chars and the expanded view at 8,000.
  It never renders HTML and never opens URLs. `copyable_reply` is the only text
  **Copy Reply** writes to the pasteboard: the finished answer on screen,
  sanitized the same way but uncapped.

**Layer 4: AppKit (macOS only)**
- **`app.rs`** (`#[cfg(target_os = "macos")]`): status item, menu, overlay, chat
  field, reply bubble, native Settings window, and the one Carbon global hot key
  (`RegisterEventHotKey`, no Accessibility). Network calls run on worker threads, never on the
  `NSApplication` run loop. Only this file converts `theme::Rgba` to `NSColor`.

## Hard rules (every agent)

1. **Loopback only.** Allow only `127.0.0.1` and `[::1]`, never `localhost` or a
   non-loopback host.
2. **Allowlist first.** A new HTTP route needs, in the same change, an entry in
   `src/paths.rs` (or `ollama.rs`'s `ALLOWED`), a row in `SECURITY.md`, and a
   contract test. Never call anything in `paths::FORBIDDEN`.
3. **Never weaken a control to get green.** This covers redirect refusal,
   single-cert TLS pinning (`tls_certs_only`, never `tls_certs_merge` or
   `danger_accept_invalid_certs`), the `ring` crypto provider installed by
   `tls.rs`, the `MAX_BODY` cap, CSRF on guarded POSTs, argv-only `lsof`, and
   asymmetric timeouts. Fix the regression, never the test.
4. **No secrets.** Never read `.env` or `CGAGENTHARNESS_API_KEY`. Never persist
   credentials or cookies, and never log the CSRF token or request bodies.
5. **No process spawning for the harness.** Launch it only by bundle ID, never with
   `Command::new`, and never with `sh -c` anywhere.
6. **Respect the layers** above: AppKit only in `app.rs`, blocking I/O never on the
   main thread.
7. **Workflows are contract-tested.** Keep actions SHA-pinned and `permissions`
   minimal. Never use `pull_request_target`.
8. **Docs follow code.** When behavior changes, rewrite the owning doc (doc map
   below) in place, not as an appended note; `docs-sync` does this.

## Contract tests

`include_str!` source-grep and behavior tests are the enforcement mechanism, not
style checks. Read the relevant one before touching networking, process spawning,
`Info.plist`, or CI.

| File | Locks down |
|---|---|
| `tests/source_contracts.rs` | no agent routes or `loop` field in `client.rs`; no forwarding headers; no dotenv in `home.rs`; `FORBIDDEN` unreachable; discovery never scans or touches the focus socket; launch by bundle ID only; Ollama loopback, OpenAI-compatible only; web lookups only via the loopback daemon (no cloud host, key, or tools); streamed replies read only through `http::EventStream` under `MAX_BODY`; the pasteboard is written once, host-only, sanitized, and never read; an unanswered message stays in memory and returns only to the chat field; sent-message recall stays in memory, records only queued messages, and only fills the chat field; Stop only drops the stream, per turn, with no cancel route; follow-up memory stays in process, bounded, forgotten on backend switch, and never reaches Harness; the chat shortcut is one Carbon `RegisterEventHotKey` registration, with no event tap, input monitor, or Accessibility request; closing the chat re-activates only the running app recorded when it opened, and never launches one |
| `tests/objections.rs` | SSRF baits rejected, CSRF injection shapes, session IDs shaped like paths, oversized bodies, token redaction in `Debug` |
| `tests/lsof_argv.rs` | argv-only loopback `lsof`; Ollama and privileged ports skipped |
| `tests/plist_contract.rs` | bundle identity key/value pairs, `LSUIElement` true (no Dock), ATS local networking true, macOS 14+ and Retina declarations, and a floor that covers the macOS 14 AppKit calls `app.rs` makes |
| `tests/tls_pin.rs` | the Harness TLS pin with real loopback handshakes (certificates minted at run time with the `rcgen` dev-dependency, `ring` only): the pinned certificate is accepted; a different certificate, or one that doesn't cover loopback, is `CertMismatch`; a plaintext listener is rejected, and `discover::resolve_reachable` never returns `Http` for a home with a pinned certificate |
| `tests/ci_workflows.rs` | every workflow under `.github/workflows` (discovered, not listed): every `uses` SHA-pinned; permissions `contents: read` except `contents: write` on `bundle.yml`'s `release` job; no `pull_request_target`; checkouts never persist credentials; every job has a timeout; caches written only from `main`; the stable leg really runs stable; pinned cargo-audit; lockfile drift rejected; release toolchain tested on macOS; bundle schedule and dispatch, with a manual `main` run publishing a full Latest release |

## Doc map (one owner per fact)

| Doc | Owns |
|---|---|
| `README.md` | what the app does, backends, setup, TLS/login flow, network boundaries |
| `docs/CONTROLS.md` | menu items, bubble messages, themes, troubleshooting |
| `docs/BUILD.md` | toolchain, local vs hosted checks, audit tool versions, packaging |
| `SECURITY.md` | asset → threat → control table, discovery/TLS/Ollama rules, non-goals |
| `docs/SPRITE-PLAN.md` | planned sprite frames and drawing changes (a plan, not shipped behavior) |
| `AGENTS.md` | this file: agent rules, architecture, contract-test map, skills |
| `CLAUDE.md` | Claude Code-only wiring (imports this file) |

## Git and PR conventions

- Commits use a short type prefix (`perf:`, `ci:`, `docs:`); older history is
  free-form.
- One concern per PR, draft until CI is green. Say when a change was verified only
  on Linux.
- Never commit `dist/`, `target/`, or a built `.app`.

## Skills

Skills are Markdown playbooks in `.claude/skills/<name>/SKILL.md` (open Agent
Skills format); `.agents/skills` symlinks to the same directory, so Claude Code
(`/<name>`) and Codex (`$<name>`) share one copy.

| Skill | Invocation | Use it for |
|---|---|---|
| `add-avatar-feature` | auto or manual | a new menu item, mood/theme state, or backend call in the right layer, with allowlist + `SECURITY.md` + tests moving together |
| `check-security-invariants` | auto or manual | a diff checked against `SECURITY.md` and the contract tests before pushing networking/auth/discovery/plist/CI changes (pair with a generic security review) |
| `rust-optimize` | auto or manual | a Clippy-driven perf/idiom pass that respects the blocking-I/O-off-main-thread and `MAX_BODY` design |
| `pr-opportunity-scan` | **manual only** | a ~3-minute read-only scan proposing 3-4 focused PRs |
| `ollama-doctor` | **manual only** | Direct Ollama config, model-tag readiness, system-prompt fitness, and bubble symptoms |
| `docs-sync` | **manual only** | rewriting stale docs in place to match the source (`--check` for report-only) |

Manual-only skills set `disable-model-invocation: true` for Claude Code and carry
`agents/openai.yaml` with `allow_implicit_invocation: false` for Codex. A new skill
needs `name` and `description` frontmatter, real test names, and a row above.

## Claude Code notes

`CLAUDE.md` imports this file and owns the Claude-only wiring: the `.claude/settings.json`
permissions, the `.env` read denial, and the web-session SessionStart hook.

## Codex notes

- Codex reads this file natively; no nested `AGENTS.md` exists to override it.
- Skills are discovered through `.agents/skills`; auto-invocable ones may trigger
  from their `description`.
- Check the actual host: Codex cloud runs on Linux, while local sandboxed runs
  may be macOS. Apply the platform caveat above and the local verification rules.
- Nothing in `.claude/settings.json` or the hook applies to Codex; follow the hard
  rules directly.
