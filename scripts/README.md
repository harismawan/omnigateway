# scripts/

Repository tooling, never shipped: benchmarks, client capture harnesses, hygiene checks, the npm
release builder and one operator tool. Commands run from the repository root.

| Folder | What lives there | Entry points |
|---|---|---|
| `bench/` | Whole-gateway benchmark harness: scripted upstreams, provider matrix, rounds, comparison; method in `docs/benchmarks/provider-matrix.md` | `bash scripts/bench/matrix.sh --gateway <argv> --cli <argv> --out <file>`; `BASE_GATEWAY=… HEAD_GATEWAY=… CLI=… bash scripts/bench/rounds.sh …`; `bun scripts/bench/compare.ts <base> <head>`; `sh scripts/bench/run-rust-gateway.sh` (launcher) |
| `capture/<client>/` | Fingerprint capture harnesses, one folder per client (`antigravity`, `claude`, `codex`, `grok`, `muse`, `qoder`); procedure in each `README.md`; `capture/pty.ts` runs a client TUI under a pseudo-terminal; `capture/recorder.ts` is the byte-exact recorder and capture reader `grok` and `qoder` share. `grok` and `qoder` also generate their sanitized fixture (`fixture.ts`) | `bun scripts/capture/codex/capture.ts <port> <out-dir>`, then that folder's `show.ts` (arguments in its README); `sh scripts/capture/grok/run.sh <leg> <grok> <dir>`, `sh scripts/capture/qoder/run.sh <node> <package> <tls> <dir> <name>` run one contained capture |
| `hygiene/` | Branch checks over git history: comments naming removed symbols, exports nothing imports | `bun run check:claims`; `bun run check:dead` |
| `release/` | Builds the npm platform packages from release archives | `bun run build:npm v1.2.3 <assets-dir>` |
| `ops/` | Operator tools for an install (the sweep wants the fleet stopped; see its doc) | `OMNI_REDIS_URL=… bash scripts/ops/cluster-bucket-sweep.sh [--apply]` (`docs/rust-cluster-bucket-sweep.md`) |
| `lib/` | Helpers shared by more than one script (`history.ts`, `subprocess.ts`, `tree.ts`) | imported only |
| `test/` | Repo-wide suites that test no single script: Bun pin, dashboard toolchain and server, `install.sh`, npm launcher | `bun run test:scripts` |

## Rules

- Scripts are TypeScript run by Bun, or shell. No Python: Bun covers sockets, TLS and
  pseudo-terminals (`Bun.spawn` with `terminal`).
- A new script goes in its area folder, never at the root of `scripts/`. Reuse a `lib/` helper
  instead of copying it; a helper with one caller stays in that caller.
- Tests sit next to the script as `<name>.test.ts` and run under `bun run test:scripts`.
- One-off investigations are not committed: record the finding in the relevant doc and keep the
  throwaway script outside the repository.
- Delete a script when nothing runs it (no caller in scripts, tests, CI, `package.json` or a
  documented procedure), and update the docs that mentioned it.
- Capture harnesses: one folder per client under `capture/`, each with its `README.md` procedure.
  Never commit raw captures; only sanitized fixtures under `crates/omni-providers/tests/fixtures/`.
