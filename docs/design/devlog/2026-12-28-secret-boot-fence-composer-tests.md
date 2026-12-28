# Secret boot fence and composer secret tests

## Goal
The five failing secret-protection tests on `goat2` pass again without weaker assertions, and the desktop boot chunk has room
under its 200,000 byte budget.

## Baseline & Audit Evidence
Observed on `c2aeb377b02c` and again on `1f3037478afa` (after #7545), Node 26.12.1, nothing changed:

| Suite | Failing tests | Introduced by | Kind |
|---|---|---|---|
| `apps/desktop/src/bootBundle.test.ts` | 1 | #7616 (`a36883c2ef8`) | product defect |
| `apps/desktop/src/preview/automation/AutomationSecretFence.test.ts` | 3 | #7637 (`b3041628a4`) | stale expectation |
| `apps/web/src/composer/ComposerSecretChipStrip.test.tsx` | 1 | #7580 (`a681684f78`) | test race |

- **Boot chunk.** `apps/desktop/src/app/desktopDataDir.ts` imported `isSensitiveCredentialPath` from `@goat2/secret-redaction`.
  The package stays external, so Electron had to load it before the first line of `main.ts`. A broken copy would stop the app
  before it can show a dialog (#5639).
- **Secret fence.** #7637 adds `submission_diagnostics` to every answer of a credential fill. It updated the exact-match
  assertions in `ScreenTabForms`, `ScreenTabParity` and `ScreenTabSecurity` and missed this suite. Kind, reason, frame origin
  and fences are the same as before. `ScreenRelay.ts` removes the diagnostics from refusals before they are sent to the host.
  The new page-origin preflight skips fields in an observed frame, whose origin is still proven in the frame's own document
  right before typing. For a selector target the preflight now requires the page's origin, also when a `role=` selector finds
  its field in a frame. That refuses more than before. The host never sends such a request:
  `crates/goat2-host-screen/src/screen/tabs/secret_fill.rs` takes a frame's origin only from an observed element.
- **Composer chip.** #7580 moved the secret tray into its own chunk. The test looked for the masked chip before that chunk had
  loaded and saw only the `[secret:API_KEY_ABCD]` placeholder in the editor. The raw key was in neither the draft, the storage
  nor the DOM. Later tests in the file passed only because the first one had loaded the chunk: the large-paste test failed when
  run alone.

## Decisions
- The path guard moves unchanged to `apps/desktop/src/app/sensitivePath.ts`. The desktop app was its only production consumer, so
  the package's export is deleted. The guard still runs synchronously before the data folder is created.
- `window/DesktopApplicationMenu.ts` loads with `mainSubsystems.ts`. Both uses run after `installSubsystems()`. A failed load of
  that chunk shows the startup error before any window or menu exists, as before.
- `bootBundle.test.ts` also checks that the guard stays in the boot chunk and the menu stays out of it.
- The fence suite compares everything except the diagnostics exactly, then checks the diagnostics and that the refusal holds no
  credential.
- The composer test waits for the chunk loads themselves, with no timer. It inspects every DOM state between the paste and the
  finished chip, and requires the browser's own paste to be stopped at once.

Boot chunk (`bootChunk(await bundleMain(false)).bytes`):

| Base | Before | After | Room under 200,000 |
|---|---|---|---|
| `c2aeb377b02c` | 199,914 | 196,136 | 3,864 |
| `1f3037478afa` (with #7545) | 199,960 | 196,182 | 3,818 |

## Active Branches/SHAs
| Branch | Owner | Scope | Base |
|---|---|---|---|
| `fix/secret-boot-fence-and-composer-tests` | lane FIX-SECRET-TESTS-BOOT | desktop boot chunk, two test suites | `1f3037478afa` |

## Verification Proofs
On the branch rebased onto `1f3037478afa`, Linux, Node 26.12.1:

- `pnpm --filter @goat2/desktop test` -> 2,916 passed, 0 failed, 12 skipped.
- `ComposerSecretChipStrip.test.tsx` -> 20 of 20 consecutive runs passed beside the composer suite (load average up to 12 on 4
  cores). Each of its five tests also passes when run alone.
- `src/composer` unit projects -> 83 files, 601 tests passed, twice.
- A paste handler changed to show the raw key for a moment fails the composer test.
- Independent read-only review -> approved, no P0 or P1. Its one P2 (check the DOM while chunks load) is fixed.

`NODE_DISABLE_COMPILE_CACHE` in the shell fails three `compileCache.test.ts` tests, on the base too. The 50 ms `waitFor` check in
`ScreenTabChromium.test.ts` failed once in an early full run (85 ms) and in no later one.

NOT RUN: the packaged desktop app, macOS and Windows, the web browser project, any Rust test (no Rust file changed).

## Open Gaps
- Closed by [2026-12-28-desktop-data-dir-startup-dialog.md](2026-12-28-desktop-data-dir-startup-dialog.md): P2 (inferred from reading code): `prepareDesktopDataDir` throws while `main.ts` is evaluated, both for a refused path (#7616)
  and for a folder it cannot create (#5723). That is before `checkDataDir`, which shows the #5639 dialog. Next step: pass both
  cases to `failStartupOnDataDir`.
