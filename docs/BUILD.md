# Build and verify

If you only want to run the app, the [README](../README.md#install) explains
how to download a release. This page is for building it yourself and running
the same checks CI runs.

## Prerequisites

The native app targets Apple Silicon macOS 14+ (`LSMinimumSystemVersion` 14.0; it calls
`NSApplication.activate`, which macOS 14 introduced). You need:

- Apple's Command Line Tools: `xcode-select --install`
- Python 3.8 or newer (`python3`, included with current Command Line Tools),
  used to read Cargo's executable path when packaging.
- Rust through [rustup](https://rustup.rs). `rust-toolchain.toml` selects Rust
  **1.88** with rustfmt and Clippy, and rustup installs it on the first `cargo`
  call in this directory.

Run commands from the repository root with rustup's binaries first on `PATH`:

```sh
export PATH="$HOME/.cargo/bin:$PATH"
rustup show active-toolchain        # should print 1.88
./scripts/ci.sh                     # fmt, Clippy, tests (and cargo-deny when installed)
./scripts/package-app.sh            # builds dist/CG-Agent-MacOS-Avatar.app
open dist/CG-Agent-MacOS-Avatar.app
```

Use `cargo clippy` from the rustup toolchain; mixing a Homebrew Clippy with
rustup's Cargo can produce incompatible compiler metadata. Packaging uses the
same pin and `--locked`, so a missing or outdated `Cargo.lock` fails instead of
changing the dependency graph during a build.

The package script creates `dist/CG-Agent-MacOS-Avatar.app`, replaces an existing
bundle at that output path, and ad-hoc signs it. It copies the executable reported
by Cargo, honoring `CARGO_TARGET_DIR` and Cargo target configuration. A failed
build or missing executable leaves the previous bundle intact. It is not notarized, and neither
the app nor build output belongs in git. Validate the result with:

```sh
./scripts/verify-app.sh
```

## Releases

The **bundle** workflow packages the `.app` with Rust 1.88 on `macos-latest`,
verifies its architecture, bundle identity, accessory/ATS settings, artwork, and
signature with `scripts/verify-app.sh`, zips it, and writes
`CG-Agent-MacOS-Avatar.zip.sha256`. To cut a release by hand, run it from the
Actions tab (*Run workflow*) on `main`: it
publishes a full release with both files, marks it Latest unless you untick
`mark_latest`, and appends the optional `notes` input to the release notes.
Other branches publish prereleases. PR CI builds and verifies the same `.app`
with Rust 1.88 before merge; publishing remains exclusive to `bundle`. The
verifier also runs locally on Apple Silicon macOS without launching the app.

## Local checks and hosted CI

For a local change, run the affected command or test target; leave the full
regression matrix to hosted CI. `./scripts/ci.sh` is available for an explicitly
requested full run of formatting, Clippy with warnings denied, and all test
targets. If `cargo-deny` is installed, it also checks dependency advisories,
licenses, sources, and version policy; otherwise it prints an explicit skip.

On Linux, including Claude Code on the web and Codex cloud, `ci.sh` covers the
portable modules and every contract test, but `src/app.rs` and the `NSWorkspace`
path in `src/launch.rs` are compiled only for macOS. `./scripts/check-macos.sh`
lints that code from Linux: it adds the `aarch64-apple-darwin` target if needed
and runs `cargo clippy --locked --all-targets --all-features -- -D warnings` for
it, in `target/check-macos`. It needs `clang` and `ar` but no macOS SDK, because
nothing is linked. `ring`'s build script still compiles C for the target, so the
script writes stub `string.h`, `assert.h`, `stdlib.h`, and `TargetConditionals.h`
headers to a temp directory. The resulting `ring` objects are not usable, so the
script only checks. If a `ring` upgrade needs another header, add it to the stub
list in the script. On macOS the script prints a note and exits 0.

A pass means the macOS-target code type-checks, borrow-checks, and is
Clippy-clean. It does not show that the code links or runs, that AppKit behaves
as intended, or that the macOS unit tests pass. AppKit changes still need the
macOS CI jobs.
Install the audit tools separately from the app's Rust toolchain:

```sh
cargo +stable install cargo-deny --locked --version 0.20.2
cargo +stable install cargo-audit --locked --version 0.22.2
cargo deny --locked check
cargo audit
```

Cargo Deny 0.20.2 matches the pinned action's bundled version. Older local
versions can fail to parse current advisories (for example CVSS 4.0). Update the
tool when that happens; do not remove advisories or weaken `deny.toml`.

Dependency fetching and advisory refreshes need network access. The HTTP tests
also bind loopback sockets. With dependencies already cached,
`CARGO_NET_OFFLINE=true ./scripts/ci.sh` suppresses Cargo registry access, but
Cargo Deny's advisory fetch is a separate operation; `cargo deny --offline
--locked check` uses cached policy data and cannot establish advisory freshness.

| Check | Local | GitHub Actions |
|---|---|---|
| fmt, Clippy, tests | Rust 1.88, current host | Current stable on Ubuntu and macOS |
| Release-toolchain compatibility | Same pinned local toolchain | Rust 1.88 tests on macOS, including AppKit |
| macOS-only code on a Linux host | `./scripts/check-macos.sh` (type-check and Clippy only; no link, no tests) | Rust 1.88 and stable tests on macOS |
| Release build and package | `./scripts/package-app.sh` then `./scripts/verify-app.sh` | Stable binary build; Rust 1.88 package verification in both `ci` and `bundle` |
| Workflows and shell scripts | `actionlint -color` and `shellcheck scripts/*.sh` | Checksum-pinned actionlint 1.7.12 plus runner ShellCheck |
| Dependency policy | Cargo Deny when installed | Required `cargo-deny` job |
| Vulnerability audit | `cargo audit` | Pinned Cargo Audit 0.22.2 on pushes, PRs, manual dispatch, and daily at 09:17 UTC |
| Secret scan | Run Gitleaks separately | Pinned Gitleaks with archive checksum verification |
| Native interaction/screenshots | Manual Computer Use on the built app | Not covered by hosted unit tests |

Scheduled audits check for newly published advisories even when the lockfile
has not changed. GitHub runs schedules from the default branch, so this trigger
starts after the workflow change is merged. Workflow linting needs network
access for its checksum-verified actionlint download.

The TLS stack is `reqwest` 0.13 on rustls with the `ring` crypto provider,
selected by `src/tls.rs` through reqwest's `rustls-no-provider` feature. 0.13
removed `tls_built_in_root_certs` (the pin that trusted nothing but the harness
leaf) in favor of `tls_certs_only`, and reqwest's own `rustls` feature would
compile `aws-lc-rs`, a C build that needs cmake. `rustls-no-provider` plus the
`ring` provider installed by `src/tls.rs` keeps the crypto 0.12 used and stays
pure Rust on every CI leg and in `package-app.sh`. That upgrade was a reviewed
change. Dependabot still ignores reqwest semver-major updates, so a later major
— which would change the TLS API again — stays a reviewed migration rather than
an automatic bump.

## Updating dependencies

All dependency-resolving build/test commands use `--locked`. Review intentional
updates to `Cargo.toml` and `Cargo.lock` together, then rerun checks; a passing
locked build verifies the committed resolution, not that every crate is the
newest published version. To refresh the lockfile by hand:

```sh
cargo update --dry-run      # list newer compatible versions without editing
cargo update                # apply them
./scripts/ci.sh             # prove 1.88 still builds and the contract tests pass
```

The crate is edition 2021, so Cargo does not hold back crates whose minimum
Rust version exceeds 1.88; if a refreshed lockfile fails to build on the pinned
toolchain, pin that crate back in `Cargo.lock` with `cargo update <crate>
--precise <version>`. Dependabot proposes Cargo and Actions updates weekly, after
a 7-day cooldown on each new release, and groups minor and patch Cargo bumps
and the `objc2*` crates into single PRs. Semver-major reqwest updates are
excluded from Dependabot on purpose (see above).

## Backend setup

Direct Ollama is selected on launch. Avatar expects a local service on
`http://127.0.0.1:11434` exposing `/api/tags` and `/v1/chat/completions`, with the
fixed model tag `qwen3.8:27b-mlx`, which needs Ollama v0.32.12 or newer. Start that
service separately; Avatar does not install models or start Ollama. Optional
[web lookups](../README.md#web-lookups-direct-ollama) also need Ollama 0.18.1 or
newer, signed in with `ollama signin`.

Selecting Harness in the menu launches or activates the installed
`CG Agent Harness.app` through Launch Services. For a headless setup, start:

```sh
cgagentharness serve
```

Use one Harness instance per home. The desktop app uses an ephemeral port;
headless serving normally uses 8790 or the `port` in `harness.json`. Avatar probes
the configured port and discovers desktop listeners with `lsof`.

`CGAGENTHARNESS_HOME` selects the home only when it is an absolute path without
`..` components; the default is `~/.CGagentHarness`. Avatar reads the port and
pinned TLS certificate from that home, never `.env`. For a temporary test home:

```sh
CGAGENTHARNESS_HOME=/absolute/path/to/test-home \
  ./dist/CG-Agent-MacOS-Avatar.app/Contents/MacOS/cg-agent
```

TLS-enabled homes require the matching `tls/server.pem`. Account-gated homes
also require login in Avatar; see [Harness setup](../README.md#harness-tls-and-login).
Only test a password replacement against an account you intend to change.
