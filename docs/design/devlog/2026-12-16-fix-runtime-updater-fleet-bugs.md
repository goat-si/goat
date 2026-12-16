# Runtime auto-updater: four fleet bugs seen on 2026-12-16

Lane `goat2_fix_runtime_updater_fleet_bugs` (lead on macbookpro2). Base `goat2@413e24d5c4`.
Class C3: the change crosses `goat2-fleet`, `goat2-host-service` and a thin `goat2-host-core` seam. No wire
contract changes. `auto-update.json` only gains an optional field (`serde(default)`).

## Evidence (read-only, 2026-12-16 ~15:00 KST)

| Machine | What `~/.goat2/auto-update.json` and the install show |
|---|---|
| lidge | `local:codex@0.178.0: 3`. `codex` resolves to `/usr/lib/node_modules/@openai/codex`, owned by root; GOAT ran `/usr/bin/npm install -g --prefix /usr @openai/codex@0.178.0` and npm failed `EACCES ... rename '/usr/lib/node_modules/@openai/codex'` (exit 243) three times. <!-- # discipline-allow: no-disk-rule-break quoted fleet evidence of the command GOAT ran, not an instruction --> |
| macmini-cf | `local:cursor@2026.12.15-99da7c2: 3`, last failure `agent update ... exited with code 1: Error: Update failed: [unauthenticated] Error` (`~/.local/bin/agent` is a real Cursor Agent 2026.09.18). `local:codex@0.178.0: 3`: Codex runs from Vite+'s Node prefix `~/.local/share/vite-plus/js_runtime/node/26.14.0` (its own npm 11.21.3, writable). No failure text survived (npm logs rotated, no host log line), and GOAT's exact npm command with `--dry-run` succeeds. The fleet audit on the coordinator board found Vite+ tracks that install (`vite-plus/bins/codex.json`), which GOAT's classifier did not recognise under `~/.local/share`. |
| owner's Mac | Updates -> Runtimes: `Cursor 2.0.21 → 2026.12.15-99da7c2` beside "agent at ~/.local/bin/agent is Grok's CLI ... not Cursor Agent" (`agent`, `cursor-agent` and `grok` all resolve into `~/.grok/downloads/agent-host-2.0.21-*`). The Vite+ `pi` (deprecated `@mariozechner/pi-coding-agent` 0.73.1) exits 0 and prints its version on stderr only. |

## Root causes in code (at the base)

1. Grok's `agent`: `classify` refuses it (`service/runtime_install_classify.rs`), but `install_snapshot`
   (`service/fleet_updater/live_backend.rs`) still reported Grok's `--version` as Cursor's current version and the
   Cursor feed as available, and `build_runtime_entry` set `update_available` from those two alone.
2. `[unauthenticated]`: every failure counted the same in `goat2_fleet::auto_update::record_round`, so a failure no
   retry can fix was tried `MAX_ATTEMPTS_PER_TARGET` (3) times, then read "failed 3 times". The runner had no
   view of which providers are turned off or signed out.
3. Broken or quiet shim: the probe (`service/runtime_install_probe.rs`) ran `--version` only on the first PATH
   match and read stdout only, so a first copy that fails, prints nothing, or prints its version on stderr left
   the row without a version and never offered it.
4. EACCES: `npm_for_prefix` checked `writable` only for the login-PATH npm, never for a prefix with its own
   `bin/npm` (lidge's `/usr`), so GOAT ran an npm that could not write the prefix. `~/.local/share/vite-plus`
   was not recognised as Vite+'s (only `~/.vite-plus` was).

## What changed

| Bug | Change |
|---|---|
| 1 | New `InstallKind::OtherProgram` for Grok answering to `agent` (real path under `/.grok/`, a Homebrew `Caskroom/grok*` folder, or a `grok*` file; POSIX and Windows classify). `install_snapshot` gives such a row no current or available version, so nothing counts it as an update; the reason stays. |
| 2 | `service/runtime_update_failure.rs` recognises failures a person must fix first (`[unauthenticated]`, npm `EACCES`/`EPERM`, Codex's "Missing optional dependency"). A failed apply's error leads with what to do (`fleet_updater/entries.rs`). The automatic runner gives such a target up at once (`goat2_fleet::auto_update::give_up`), sets no backoff for it, and keeps the reason in `auto-update.json` (`gaveUpReasons`), so later rounds read `<delta>: <reason>`. `service/runtime_providers.rs` holds back runtimes whose GOAT providers are all turned off or signed out (`AutoUpdateHost::providers`, read from the host's provider list); the Update dialog still offers them. |
| 3 | The probe reads one `--version` run (stdout, else a version on stderr when it exited 0) and, when the first PATH copy gives no version, tries the later copies in PATH order (at most 4, source `next`) and uses the first that answers; the broken copy is listed as shadowing. The post-update version check reads stderr the same way. |
| 4 | On POSIX an npm prefix this user cannot write is refused before npm runs, saying who must update it. `~/.local/share/vite-plus` is Vite+'s, like `~/.vite-plus`. GOAT's npm installs pass `--include=optional`. The post-update `--version` check already refused to call a broken install updated; it now also says to reinstall with optional dependencies. |

`record_from` moved from `goat2-host-core/src/runtime_locations.rs` to `service/runtime_providers.rs`, so
`host-core-src-lines` went from 91485 to 91459 despite the new adapter method.

## Decisions

- A sign-in or permission failure gives up at once and says what the person must do; the outcome stays
  `Failed` (the contract has no other "needs a person" outcome).
- Runtimes whose GOAT providers are all turned off or signed out are not automatic-update candidates; an unknown
  sign-in counts as in use; runtimes no provider names (OpenCodex, PATH-only CLIs) are unaffected.
- A version on stderr counts only when `--version` exited 0 and printed nothing on stdout (#4769 stays: a warning
  beside a version on stdout never counts).
- The PATH fallback and stderr reading are POSIX only; the Windows probe is unchanged.
- Slice B's delegated child stopped twice after setup without code; the lead implemented slice B.

## Verification (code head `7ace80b0ae`; gates rerun on `e9b96c69fe`, which adds only this devlog)

| Check | Result |
|---|---|
| Red runs before each fix | 4 slice B tests failed (`9fa3732316`), 3 slice A tests failed (`df30b44e66`, `3fa381abdd`, `91c8a5ced8`), 3 fold-in tests failed (`eb4d868800`), 2 review-P2 tests failed (`baeb873464`); each for the bug's reason |
| `cargo test -p goat2-host-service --lib` | 672 passed, 0 failed, 1 ignored (pre-existing) |
| `cargo test -p goat2-fleet` | 113 passed, 0 failed |
| `cargo test -p goat2-host-core --lib -- auto_update runtime_locations` | 2 passed, 0 failed |
| `cargo fmt --all --check`, `cargo clippy -p goat2-fleet -p goat2-host-service -p goat2-host-core --all-targets -- -D warnings` | exit 0, exit 0 |
| `node scripts/check-ratchets.ts`, `node scripts/check-discipline.ts 413e24d5c4` | exit 0, 0 findings; host-core-src-lines 91459 / 91495 |
| Review | terra (high) round 1 APPROVE, no P0/P1; both P2s (quiet first copy, a second `--version` run) fixed red-first |

NOT RUN: Windows execution (the changed Windows classify is covered by unit tests on macOS only); a live automatic
round on lidge or macmini-cf (both were repaired by hand by another lane today); GOAT 1 parity by source (no v1
updater source for this area was found in the repository).

## Follow-ups (not in this change)

- macbookpro2 has Grok's `agent` first and a real Cursor Agent later on PATH; the Cursor row now shows Grok's
  refusal and no versions, but it could use the later real Cursor copy. Provider launch has the same ambiguity
  (`goat2-host-engines/src/providers/binary_identity.rs`, per the fleet audit).
- Windows probe: stderr-only versions and the later-copy fallback.
