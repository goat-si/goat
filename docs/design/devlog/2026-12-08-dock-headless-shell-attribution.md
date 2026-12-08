# Headless browsers flash the GOAT 2 icon in the Dock on macOS 27 (DOCK-2)

## Goal
On macOS, a headless Chromium (or any other program without an app bundle) started anywhere under
GOAT 2, whether by GOAT's own helpers or by agent work such as Playwright tests, never shows a GOAT 2 icon in the Dock.
TCC responsibility (computer use, screen recording) and host supervision stay as they are.

## Baseline & Audit Evidence
Baseline `origin/goat2` 59e994b741 (2026-12-08).

- Reported (owner, Nightly 20261207.5, which contains #4311 and #4349): the GOAT 2 icon flashes in the Dock
  again. Coordinator capture on the owner's Mac: a short-lived LaunchServices entry named "GOAT 2 (Nightly)",
  bundle id `si.goat.goat2.nightly`, whose executable is Playwright's cached `chrome-headless-shell`.
- Inferred from code: GOAT's own launch paths never start that binary. The browser helper passes Playwright's
  `chromium.executablePath()` explicitly (`apps/browser-helper/src/pageAdapter.ts:982`), which resolves to the
  full Chromium ("Google Chrome for Testing.app") under the Nightly binary (observed now). html.render only uses
  /Applications Chrome/Chromium, Chrome names on PATH, or `<data_dir>/tools/chrome-headless-shell`
  (`crates/goat2-host-assets/src/html_render/browser_install.rs:107`). Playwright picks the cached headless shell
  for headless launches without an executable path, that is, for agent work under GOAT threads (Playwright tests, scripts).
- Observed now (Nightly 20261207.5, checksum verified, scratch data dir, macOS 26.6.2): 150 s idle, 0 browser launches.
- Observed (coordinator, owner's Mac, macOS 27.2, from a GOAT thread shell, probes v1-v7 written by this lane;
  output is names, bundle ids and type sequences only):
  - every `chrome-headless-shell` started under the app registers as "GOAT 2 (Nightly)" with types
    Foreground>UIElement (the Foreground stage is the Dock tile). Removing `__CFBundleIdentifier`, an
    environment of only PATH/HOME/TMPDIR, `responsibility_spawnattrs_setdisclaim`, `setsid` and `launchctl asuser`
    all leave it so.
  - an orphan reparented to launchd in the same coalition, a separate launchd job, or a parent that is itself
    registered with LaunchServices under its own bundle gives a non-GOAT identity: macOS 27.2 gives an unbundled
    program the identity of its nearest registered ancestor on the live parent chain.
  - an unregistered bundled parent (including the Nightly `Helper` binary) and an unbundled tool with an embedded
    `__info_plist` do not help (the tool itself becomes "GOAT 2 (Nightly)").
  - a nested LSBackgroundOnly .app whose executable checks in and then `execv`s another program keeps the
    registration on the same pid: shells started later, directly, through `sh` or through the GOAT main binary as
    Node, register as that background helper (no Foreground), and their responsible process stays the GOAT app.
- Observed now (macOS 26.6.2): the same probes give `chrome-headless-shell`, bundle id NULL, BackgroundOnly>UIElement in
  every case, so 26.x never showed the flash.
- GOAT 1 (`dev` ca0fe7bcd0): starts headless Chrome with a plain spawn and nothing macOS-specific
  (`apps/server/src/htmlRender/headlessChrome.ts:191`, `apps/server/src/preview/ServerBrowserContexts.ts:143`).

## Decisions
- Fix at the host's launch, not per spawn site: everything a GOAT 2 thread or helper starts descends from the host,
  and agent programs are outside GOAT's control. (lane, by proof above)
- The packaged macOS app starts goat2-host through `<App> Host.app` in `Contents/Frameworks` (LSBackgroundOnly, bundle
  id `<app id>.host`). Its launcher (`apps/desktop/native/host-launcher/main.swift`) checks in with LaunchServices
  with activation policy `.prohibited` and then `execv`s `Contents/Resources/bin/goat2-host`. The host keeps its pid
  (exit code, stdin, process group for HostSupervisor), its path (sibling discovery, CLI shims, service install), its
  own signature, and the app as responsible process (TCC, computer use).
- Rejected: disclaiming responsibility (no effect on 27.2, and it would move TCC prompts to agent binaries);
  launchd jobs or a LaunchServices-launched helper (new coalition, but responsibility leaves the app, breaking embedded
  computer use, `crates/goat2-host-cua/src/cua/permissions.rs` HostTcc); reparenting the host to launchd (loses
  waitpid exit codes the supervisor uses); an embedded Info.plist in goat2-host (no effect on 27.2).
- A packaged macOS app without the launcher starts the host directly and logs that the launcher is missing.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_dock_headless_shell` | DOCK-2 lane | Host.app launcher, packaging, desktop host start | see PR (2026-12-08) |

## Verification Proofs
- `node --test src/backend/hostLaunch.test.ts` (apps/desktop): failed before the module existed, 4/4 pass after.
- Launcher built with the build script's `swiftc` line (macOS 26.6.2): the pid is the same before and after the exec,
  exit code 7 and stdin pass through, a missing program exits 127 with a message, and a missing argument exits 64.
- `node --test scripts/release/verify-release-artifacts.test.ts`: 8/8 pass; with the verifier change reverted 2 fail
  (the Host.app check and the missing-Host.app problem).
- macOS 27.2 (coordinator, owner's Mac, probe v8: the branch launcher source byte for byte, sha256 prefix
  f7f607e2f1c319d7, in a throwaway LSBackgroundOnly Host.app; 3 real Playwright `chromium.launch({headless:true})`
  runs on the installed Nightly's browser-helper playwright-core with the Nightly binary as Node):
  before (direct) 4 registrations, all "GOAT 2 (Nightly)" with a Foreground stage; after (through the launcher)
  3 registrations, all the Host helper, BackgroundOnly>UIElement, 0 GOAT-named, 0 Foreground; the runner's responsible
  process is the GOAT app in both.
- `scripts/build-dev-app.sh --channel dev --no-install --ad-hoc` on ba48b3cad7 (macOS 26.6.2): exit 0, including the new
  `codesign --verify --strict` of Host.app and the signed-app helper checks. The bundle has bundle id
  `si.goat.goat2.dev.host`, LSBackgroundOnly true, empty entitlements, and the app passes `codesign --verify --deep --strict`.
- That Dev app, run with a scratch data dir and port: desktop.log says the host starts through Host.app; goat2-host is
  the app's direct child running from `Contents/Resources/bin`; LaunchServices lists its pid as "GOAT 2 (Dev) Host"
  (BackgroundOnly) while the app stays "GOAT 2 (Dev)" (Foreground); the host's responsible process is the app (the input
  `HostTcc` reads); `/health` 200. Computer use answers `computer_use_permission_pending` (fresh, never-granted Dev app).
- Gates on ba48b3cad7: `pnpm -r typecheck` 0, `pnpm check:ratchets` 0, `node scripts/check-discipline.ts` 0 findings,
  strict `tsc` over the touched release scripts 0.
- Review: Codex gpt-6.1-terra xhigh, round 1 on ba48b3cad7: APPROVE, no P0/P1. P2 (kept): a bundle without its launcher
  starts the host directly and only logs it; release verification refuses such a bundle.
- NOT RUN: a Developer ID signed and notarized build with this change (release CI covers it); computer use with real TCC
  grants on a build with this change (grants need a person in System Settings); the packaged app on macOS 27.2 (the 27.2
  proof used the same launcher source in a probe bundle); `cargo fmt`/`clippy` (no Rust change).

## Open Gaps
1. Confirm on the next Nightly on macOS 27.2 with the Dock watcher that agent Playwright runs register as the Host helper.
