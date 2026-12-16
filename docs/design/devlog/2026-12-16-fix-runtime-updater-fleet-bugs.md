# Runtime auto-updater: four fleet bugs seen on 2026-12-16

Lane `goat2_fix_runtime_updater_fleet_bugs` (lead on macbookpro2). Base `goat2@413e24d5c4`.
Class C3: the change crosses `goat2-fleet`, `goat2-host-service` and a thin `goat2-host-core` seam. No wire
contract changes. `auto-update.json` only gains an optional field (`serde(default)`).

## Evidence (read-only, 2026-12-16 ~15:00 KST)

| Machine | What `~/.goat2/auto-update.json` and the install show |
|---|---|
| lidge | `local:codex@0.178.0: 3`. `codex` resolves to `/usr/lib/node_modules/@openai/codex`, owned by root; GOAT ran `/usr/bin/npm install -g --prefix /usr @openai/codex@0.178.0` and npm failed `EACCES ... rename '/usr/lib/node_modules/@openai/codex'` (exit 243) three times. |
| macmini-cf | `local:cursor@2026.12.15-99da7c2: 3`, last failure `agent update ... exited with code 1: Error: Update failed: [unauthenticated] Error` (`~/.local/bin/agent` is a real Cursor Agent 2026.09.18). `local:codex@0.178.0: 3`: Codex runs from the Vite+ Node prefix `~/.local/share/vite-plus/js_runtime/node/26.14.0` (its own npm 11.21.3, writable). No failure text survived (npm logs rotated, no host log line), and GOAT's exact npm command with `--dry-run` succeeds, so that cause is not determined. |
| owner's Mac | Updates -> Runtimes: `Cursor 2.0.21 → 2026.12.15-99da7c2` beside "agent at ~/.local/bin/agent is Grok's CLI ... not Cursor Agent". |

## Root causes in code

1. Grok's `agent`: `classify` refuses it (`service/runtime_install_classify.rs`), but `install_snapshot`
   (`service/fleet_updater/live_backend.rs`) still reports Grok's `--version` as Cursor's current version and the
   Cursor feed as available, and `build_runtime_entry` sets `update_available` from those two alone.
2. `[unauthenticated]`: every failure counts the same in `goat2_fleet::auto_update::record_round`, so a failure no
   retry can fix is tried `MAX_ATTEMPTS_PER_TARGET` (3) times and then reads "failed 3 times". The runner has no
   view of which providers are turned off or signed out.
3. Broken shim: the probe (`service/runtime_install_probe.rs`) runs `--version` only on the first PATH match;
   when that exits non-zero the row has no version and is never offered, even with a working copy later on PATH.
4. EACCES: `npm_for_prefix` checks `writable` only for the login-PATH npm, never for a prefix with its own
   `bin/npm` (lidge's `/usr`), so GOAT runs an npm that cannot write the prefix.

## Plan

Slice A (probe and rows; terra task 1): bugs 1, 3, 4a, plus `--include=optional` on GOAT's npm installs.
Slice B (automatic rounds; terra task 2): bug 2, a no-retry class for failures a retry cannot fix (sign-in,
EACCES, missing optional platform package after an update), and the post-update `--version` proof (4b).
Each bug gets a red test committed before its fix. Two review rounds at most (terra), only P0/P1 block.

## Decisions

- A sign-in or permission failure gives up at once and says what the person must do; the outcome stays
  `Failed` (the contract has no other "needs a person" outcome), and its detail names the action instead of
  "failed 3 times".
- Runtimes whose GOAT providers are all turned off or signed out are not automatic-update candidates. The
  Update dialog still offers them; a person decides there.
- The probe's fallback to a later PATH copy is POSIX only; the Windows probe is unchanged.

## Verification

(filled in at C)
