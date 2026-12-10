# Computer use development: one stable Dev helper, local cua-driver swaps and benchmarks

On macOS, computer use runs through **GOAT 2 Computer Use (Dev).app** (bundle id `si.goat.goat2.dev.computer-use`).
That helper holds the Accessibility and Screen Recording grants and runs `cua-driver` as its own child, so macOS charges
the driver's work to the helper. This guide is for any maintainer, with any Apple certificate, who builds that helper,
swaps in a locally built `cua-driver`, and measures the difference, while macOS keeps **one** privacy entry for the
helper across every rebuild.

## Why signing decides how many privacy entries you get

macOS privacy settings (TCC) remember an app by its *designated requirement*, the rule its signature says every future
build must meet:

| How the helper is signed | Designated requirement | What a rebuild does |
|---|---|---|
| ad-hoc (no certificate) | this build's code hash | new entry, new prompts, every rebuild |
| any Apple Development or Developer ID Application certificate | `identifier "si.goat.goat2.dev.computer-use" and anchor apple generic and certificate leaf[subject.OU] = "<your team>"` | same entry, no prompt |

The Dev requirement names only the bundle id and your team, so a new build, a different `cua-driver` inside it, a
renewed certificate, or a move between Apple Development and Developer ID within the same team all keep the entry.

## One-time setup

1. **Get a certificate** (either works):
   - *Apple Development*, free with any Apple ID: Xcode > Settings > Accounts > add your Apple ID > Manage Certificates
     > + > Apple Development.
   - *Developer ID Application*, if you are in a paid Apple Developer Program team.
2. **Check that the keychain can sign with it**: `security find-identity -v -p codesigning` lists it as valid.
3. **Build once from a logged-in desktop session**, not over SSH: SSH sessions cannot use the login keychain, and the
   build then falls back to ad-hoc (it says so).

The build scripts pick the identity themselves (`scripts/lib/mac-sign-identity.sh`):

| Situation | What signs the Dev helper |
|---|---|
| `--sign-identity <name or SHA-1>` or `GOAT2_CUA_SIGN_IDENTITY` (or `GOAT2_MAC_SIGN_IDENTITY`) | that identity; an error if it is missing or cannot sign (never a silent fallback) |
| default ("auto") | the keychain's Developer ID Application identity, else its Apple Development identity, of any team; with several, the first by name, and the build prints a one-line hint to pin another |
| `--ad-hoc`, no usable identity, or a session that cannot sign | ad-hoc, with a one-line note that every rebuild will ask again |

Nightly and Stable builds are different on purpose: they take only the release team's Developer ID Application
identity (the team goat2-host pins in `crates/goat2-host-cua/src/cua/permissions/signature.rs`) and never fall back.

## Clean up old duplicate entries once

If earlier ad-hoc builds or a raw `cua-driver` left rows behind:

1. Quit GOAT 2 (Dev) and anything that started the helper.
2. Open System Settings > Privacy & Security > **Accessibility**, select each old *GOAT 2 Computer Use (Dev)* and
   *cua-driver* row, and remove it with **−**. Do the same under **Screen & System Audio Recording**.
3. Or, for the helper's own rows only:
   `tccutil reset Accessibility si.goat.goat2.dev.computer-use` and
   `tccutil reset ScreenCapture si.goat.goat2.dev.computer-use`. Never run `tccutil reset` without a bundle id: that
   clears every app's grants. Rows of a bare `cua-driver` binary have no bundle id; remove them in System Settings.
4. Build a team-signed helper (below), start it once, and allow it when macOS asks. That entry is the one that stays.

## Build the Dev helper

```sh
pnpm cua:dev-helper                          # scripts/build-computer-use-helper.sh --channel dev
pnpm cua:dev-helper --arch arm64             # one arch: faster than the default universal build
pnpm cua:dev-helper --dry-run                # print the plan: identity, team, requirement, driver; build nothing
```

It prints the helper's path, cached by the hash of its inputs in `~/.cache/goat2/computer-use-helper/dev/<hash>/`.
After a team-signed build it prints the signer, team and designated requirement. To check one yourself:

```sh
codesign -dvv "<path>/GOAT 2 Computer Use (Dev).app"     # Identifier and TeamIdentifier
codesign -d -r- "<path>/GOAT 2 Computer Use (Dev).app"   # designated => identifier ... leaf[subject.OU] = "<team>"
```

`scripts/build-dev-app.sh --no-install` (the whole GOAT 2 (Dev) app) resolves the identity once and signs the app,
`goat2-host` and the helper with it: goat2-host accepts a team-signed Dev helper only from its own app's team.

## Swap in a locally built cua-driver

```sh
pnpm cua:dev-helper --cua-driver ~/src/cua-driver/target/release/cua-driver
# or: GOAT2_LOCAL_CUA_DRIVER=<path> pnpm cua:dev-helper
```

The script checks the file is a Mach-O executable with the target arch and that `--version` prints
`cua-driver <version>`, stages it in `Contents/Resources/cua-driver/` in place of the pinned release, and signs the whole
bundle with the same identity, so the privacy entry stays. With a local driver the arch defaults to this Mac's.
`cua-cursor-theme`, `LICENSE` and `THIRD_PARTY_NOTICES.md` come from the driver's folder when all three are there,
otherwise from the pinned release. A driver whose version is not the pinned one (`crates/goat2-host-cua/src/cua/pin.rs`)
works in the helper and in the benchmark, but a team-signed GOAT 2 (Dev) app refuses a helper whose driver is not the
pinned version; the script prints a note when that applies. Local drivers are a Dev-only option.

## Benchmark before and after

```sh
pnpm cua:bench --out before.json                                      # pinned driver
pnpm cua:bench --cua-driver <path> --out after.json --compare before.json
pnpm cua:bench --helper "<path>/GOAT 2 Computer Use (Dev).app" --iterations 50
pnpm cua:bench --dry-run                                              # the plan; starts nothing
```

`scripts/bench-cua-dev.ts` builds (or takes) the Dev helper, checks its bundle id and signature, and measures it
through the helper app itself:

| Metric | What it times |
|---|---|
| `service.cold_start_ms` | starting the helper until its greeting |
| `service.permissions_rtt_ms` | one grant read round trip (the helper's ping) |
| `service.list_apps_ms` | an app listing through a short-lived driver |
| `mcp.cold_start_ms` | starting an MCP session until `initialize` answers |
| `mcp.check_permissions_ms`, `mcp.list_windows_ms` | MCP query latency |
| `mcp.window_state_ms` | `get_window_state` of the target app's window: accessibility tree plus capture |
| `rss.service_kb`, `rss.mcp_tree_kb`, `rss.driver_kb` | resident memory of the helper's process tree and of the driver |

Each metric reports n, p50, p95, min, max and mean (nearest-rank percentiles, warm-up calls excluded). A metric whose
call needs a grant the helper does not have is marked `skipped` with the driver's reason, and the run goes on.
Benchmark a helper that holds both grants: without them `service.permissions_rtt_ms` measures the helper waiting about
two seconds for a "no" to settle (`PermissionSettle.swift`), not a round trip.
`--compare` prints p50 and p95 before and after with the change in percent. Close other heavy work while measuring,
keep the target app (`--target-bundle-id`, default Finder) open with a window, and compare runs from the same Mac.

## Security invariants

- **Dev and production stay apart.** The Dev helper has its own bundle id, so its grants never apply to
  *GOAT 2 Computer Use* or *GOAT 2 Computer Use (Nightly)*, and theirs never to it. Release and Nightly helpers and apps
  must carry the release team's signature; goat2-host refuses any other.
- **One team per app and helper.** goat2-host accepts a Dev bundle signed by any team, pinned with `codesign -R=` to that
  team and bundle id, and a team-signed GOAT 2 (Dev) app runs only a helper of its own team. An ad-hoc Dev app may run
  an ad-hoc or a team-signed Dev helper.
- **Never grant a raw `cua-driver`.** A bare binary has no bundle id: its entry follows the file's code hash (a new row
  per build) and any process that runs that file inherits the grants, with no parent check. Inside the helper the
  driver runs only as the helper's child, from the helper's sealed bundle, with the helper's grants.
- **The Dev helper serves any process of your user** (it is built with `GOAT2ComputerUseAllowAnyParent` so a terminal
  or an unpackaged Electron can drive it). Grant it only on your own development Mac.
- **Local drivers never reach a release.** `--cua-driver` is refused for Nightly and Stable.

## Windows and Linux

There is no TCC equivalent and no helper app. On Windows the host runs the bundled `cua-driver.exe` (with its UI
Automation helper) directly; local builds need no certificate, and release files are signed through SignPath
([windows-signpath.md](./windows-signpath.md)). On Linux, access comes from the X11 session or the desktop portal, not
from a code signature. `pnpm cua:bench` measures the macOS helper only; `--dry-run` and its tests run anywhere.

## Tests

`bash scripts/test-mac-sign-identity.sh` (identity choice and `build-computer-use-helper.sh --dry-run` against a fake
keychain) and `node --test scripts/bench-cua-dev.test.ts` (the benchmark against a fake helper) run in CI without a
certificate or grants. `scripts/test-dev-app-signing-preflight.sh` covers the signing preflight of both build scripts.
