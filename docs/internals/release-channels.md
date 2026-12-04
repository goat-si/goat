# Release channels

GOAT ships two release channels from one workflow, `.github/workflows/goat-nightly.yml`. This page records why the channels look the way they do and the rules that keep them consistent. Runner and signing setup live in [the Mac release runner guide](../operations/goat-mac-release-runner.md); the user view lives in [Updating GOAT](../user/updating.md).

## Where releases go

Every release is published to the public binary repository **goat-si/goat-releases**, which predates goat-si/goat becoming public. The desktop feed (`DESKTOP_UPDATE_REPOSITORY`), the SSH runtime supply and `goat update` (`CLI_RELEASE_REPOSITORY` in `packages/shared/src/cliRelease.ts`), and the install scripts all read from that one repository, so one publication updates every consumer.

Every release can also be mirrored on goat-si/goat itself: the publish job attaches the same files as the goat-releases release (installers, runtime archives, runtime manifest, desktop feed files and `SHA256SUMS`), tagged at the built commit, with nothing committed. Installed apps still update from goat-releases. It needs the goat-releases App installed on goat-si/goat with Contents and Workflows write (`GITHUB_TOKEN` cannot create a release at a commit whose workflows differ from the default branch) and the repository variable `GOAT_SOURCE_RELEASES_PUBLISH=true`. Without the variable the step is skipped; with it but without the App installation, the token step fails after goat-releases has already published. Moving the runtime supply and `goat update` there is then the one line `CLI_RELEASE_REPOSITORY`, once goat-si/goat carries every version that installed apps still pin. Releases published before the variable was set exist only in goat-releases; the publisher skips a nightly once a newer one exists in the target, so copy any older ones first, oldest first, with `gh release download` and `publish-nightly-release.ts --repo goat-si/goat --assets-only --target <the commit in the release name>`. The install scripts stay committed in goat-releases.

Each release carries the same set of files on both channels:

- desktop installers: signed and notarized macOS DMG and ZIP (arm64, x64), Windows NSIS (x64, arm64), Linux AppImage and `.deb` (x64, arm64), with blockmaps;
- electron-updater manifests, merged across architectures (`<channel>-mac.yml`, `<channel>.yml` for Windows, `<channel>-linux.yml`, `<channel>-linux-arm64.yml`);
- CLI runtime archives `goat-<version>-<platform>-<arch>.tar.gz` (`.zip` on Windows) for darwin-arm64, linux-x64, linux-arm64, win32-x64 and win32-arm64, which SSH hosts download to run the matching server;
- runtime compatibility manifest `goat-<version>-runtime.json`, also embedded as `goat-runtime.json` beside each archive’s executable. Clients use it to choose a compatible fallback before transferring an archive;
- `SHA256SUMS` covering every file, the install scripts, and third-party notices.

## Channels

|                  | Nightly                                                  | Stable                                                                                |
| ---------------- | -------------------------------------------------------- | ------------------------------------------------------------------------------------- |
| Built from       | `dev`: manual `workflow_dispatch` (`--ref dev`)          | a published nightly's `dev` commit, promoted manually (`--ref dev`, `channel=stable`) |
| Version          | `X.Y.Z-nightly.YYYYMMDD.N`                               | `X.Y.Z`                                                                               |
| GitHub release   | prerelease, never latest                                 | full release, marked latest                                                           |
| Update manifests | `nightly*.yml`                                           | `latest*.yml`                                                                         |
| Desktop app      | "GOAT (Nightly)", its own app ID                         | "GOAT"                                                                                |
| Retention        | pruned once outside the newest 30 and older than 30 days | kept                                                                                  |

`X.Y.Z` is the patch after the newest stable tag in goat-releases, or the version in the four release manifests when that is higher, so a minor or major bump is still a one-line manifest change. Everything else follows from the version string: `resolveDesktopUpdateChannel` picks the branding and the feed channel, and `cliReleaseChannelOf` picks the runtime channel. A build therefore cannot ship with a feed that disagrees with its name.

Both channels share one workflow because they differ only in version, manifest prefix, and release type. A separate stable workflow would duplicate the signing, verification and publish gates that the pre-push guard pins, and the two copies would drift.

## Manual-only operation on `dev`

`goat2` is now the repository's default branch while `dev` is the GOAT 1 maintenance branch. Daily `schedule` triggers have been removed from `.github/workflows/goat-nightly.yml` on `dev`, so GOAT 1 builds and releases run only when manually dispatched against `--ref dev` (GitHub Actions keeps the workflow registered via a minimal `workflow_dispatch`-only stub on `goat2` that refuses accidental runs on non-`dev` refs).

Use the one-command helper script for ongoing GOAT 1 releases:

```bash
# Nightly from latest origin/dev HEAD (dry-run by default; add --publish to ship)
bash scripts/release-goat1-manual.sh --channel nightly --publish --watch

# Promote a published nightly commit to stable (bypasses soak/hold when --sha is given)
bash scripts/release-goat1-manual.sh --channel stable --sha <commit> --publish --watch
```

Equivalent raw `gh` command:

```bash
gh workflow run goat-nightly.yml -R goat-si/goat --ref dev \
  -f channel=stable -f sha=<commit> -f publish=true
```

## Stable promotion

Because `dev` is no longer the default branch, manual runs always pass `--ref dev` so they use `dev`'s copy of the workflow and any workflow fix applies on the next run. When `channel=stable` is dispatched without `sha`, `.github/scripts/release-train.cjs` promotes the newest published nightly that

- was published at least 24 hours ago,
- is newer than the current stable and its commit has not shipped as stable,

while no open issue carries the `release-blocker` label and the repository variable `GOAT_STABLE_HOLD` is not `true`. Otherwise it publishes nothing that day. `.github/scripts/release-train.cjs` makes the decision; the workflow runs it from its own commit, so an older nightly commit is promoted under the current rules. The build takes hours, so the serialized publish job checks again right before it creates the publishing token: a blocker opened or a hold set during the build still stops a scheduled promotion, and every release rechecks its version against goat-releases, so a nightly and a stable that ran side by side cannot publish a version that sorts below the other. When the recheck stops a release, the failed publish job keeps the run's hand-offs, so “Re-run failed jobs” after the blocker closes or the hold lifts publishes the same build without rebuilding it.

A promotion rebuilds exactly the nightly's commit with the plain version `X.Y.Z` of that nightly's base, signed and verified like every build. It never builds anything the nightly did not. The next nightly is then a prerelease of `X.Y.(Z+1)`, so no manifest bump is needed after a release.

To stop stable releases, label an issue `release-blocker` (and close it to resume), or set `GOAT_STABLE_HOLD=true` for a longer freeze. A manual run with `channel=stable` applies the same rules; with `sha` set to a published nightly's commit it promotes that nightly at once, without the soak, blocker or hold rules (`gh workflow run goat-nightly.yml --ref dev -f channel=stable -f sha=<commit> -f publish=true`). A hotfix therefore merges to dev, ships as a manual nightly of its commit, and is promoted by `sha`; it carries whatever else dev holds by then.

## Side-by-side desktop state

A packaged nightly or preview build (dated or PR) keeps its state in `~/.goat/desktop-nightly` and stable keeps
`~/.goat/desktop` (`resolveDesktopBaseDir` in `apps/desktop/src/app/DesktopStatePaths.ts`). The
bundled server derives everything from that base directory, so the split covers its database and
secrets too. On a nightly's first launch `apps/desktop/src/app/DesktopChannelStateMigration.ts`
copies stable's state before any layer exists: anything that touches the state directory earlier
would create the destination and stop the copy, because a destination that exists is never
overwritten.

A PR build keeps stable's app id and Computer Use helper (`usesNightlyDesktopState` in
`apps/desktop/src/updates/updateChannels.ts`), so only its state moves: it shares the nightly home
with an installed Nightly, and the server owner lock lets one of them run at a time. When the
nightly home already exists, state an earlier PR build left in `~/.goat/desktop` is not copied.

The copy keeps stable's environment id and secrets, since the database holds data encrypted with
them, so two servers answer as one machine. It therefore starts with an automation hold
(`apps/server/src/automationHold.ts`), cleared only by a person from Settings. **Code that acts on
its own** (a Scheduler source, a timer, a recovery pass at startup, an inbound hub or webhook route)
**must check the hold** or wait for its release; Scheduler sources skip while held unless registered
with `whileAutomationHeld: "run"`. Work a person starts on the copy runs, but automatic
continuations, including delegated task completion wakes, wait for the hold to clear.

Both databases point at the same worktree folders. Storage cleanup ignores worktree roots inside another
local GOAT home and keeps any worktree another home's database binds, re-reading those bindings while it
holds the worktree (`apps/server/src/otherGoatHomes.ts`). Every server joins a machine-wide lease
registry in `~/.goat/workspace-leases` (`apps/server/src/workspace/workspaceLeaseRegistry.ts`), so a
removal in one app turns away a turn starting in the other, and the reverse. A server that cannot join it
does not start: without it, the other app's removals cannot see this one's work.

## Version rule

Every build carries exactly one version, and the desktop bundle, the server inside it, and the SSH runtime archive all report it. SSH remotes download the runtime archive named after the server's version, so a server that reports a version nobody published (#339) breaks every remote. The source manifests always hold the plain base `X.Y.Z`; a build stamps its full version into all four with `node scripts/update-release-package-versions.ts <version>` before anything is built.

| Build                | Version                               | Ordered by                                             |
| -------------------- | ------------------------------------- | ------------------------------------------------------ |
| Stable               | `X.Y.Z`                               | the base                                               |
| Nightly              | `X.Y.Z-nightly.YYYYMMDD.<run>`        | date, then the workflow run number                     |
| Preview (PR builds)  | `X.Y.Z-pr.<pr>.<run>`                 | run number within one PR                               |
| Local or dev desktop | `X.Y.Z-dev.<commit unix time>.g<sha>` | commit time; SSH refresh reads it from the version too |

Only a published stable release may report the bare `X.Y.Z`. `scripts/build-desktop-artifact.ts` gives a local build of a plain base the dev version automatically, and `--build-version` (or `GOAT_DESKTOP_VERSION`) is stamped into all four manifests for the build step, then restored. Outside CI nothing ships with the bare base. In CI the release jobs stamp the manifests first and the build packages that version. With `--skip-build` the server is already built, so a bundle version that differs from the manifests fails with the stamp command. To bundle a local SSH runtime, build it at the same version: `node scripts/dev-runtime-archive.ts --version <desktop version>`.

Three checks hold the rule:

- `build-desktop-artifact` runs the built server's `--version` and fails unless it equals the bundle version, on every platform and in every build, local or CI.
- The nightly prepare job stamps the base into its checkout and runs `check-release-version.ts --candidate <version> --published-tags <file>`: the version must sort above the newest stable and the previous build of its channel. A stable promotion also fails when the nightly's base differs from the next stable base.
- The CLI jobs verify each published runtime archive with `smoke-cli-archive --expect-version`. A custom desktop build that embeds archives also checks them against its version with `validateSshRuntimeArchives`.

## Publishing gate

Building and publishing are separate decisions:

goat-ci does not run when commits land on dev. A maintainer starts it by hand (`gh workflow run goat-ci.yml --ref dev`, lane `all` by default); a run named `goat-ci all on dev` that succeeds marks its commit green. The nightly's daily schedule builds the newest green dev commit, so merges that land while goat-ci runs no longer cost the day's nightly. It does nothing when that commit is already a published nightly, or when it is an ancestor of the newest published nightly's commit: a manual run may have shipped a newer commit than the newest green one, and a later nightly must never carry older code than the one before it. When the two commits have diverged, neither is newer, so the run fails instead of guessing. `release-train.cjs nightly` makes this decision with GitHub's compare API. A manual run builds the newest green commit under the same rules, or any dev commit given as `sha` (`gh workflow run goat-nightly.yml --ref dev -f sha=<commit> -f publish=true`), older or not, which is how to ship a fix before its full run finishes. A run that loses that race during the build stops at publishing, because its version no longer sorts above the newest nightly.

- With the repository variable `GOAT_RELEASES_PUBLISH` unset, the schedule starts nothing, and a manual run of the nightly workflow builds, signs and verifies everything, then stops. The verified files stay for 72 hours in the run's draft release `goat-nightly-staging-<run id>--release-assets` in goat-si/goat (`node scripts/nightly-staging.ts get --repo goat-si/goat --tag goat-nightly-staging-<run id> --names release-assets --dir release` with `GOAT_RELEASES_TOKEN` set to a token with push access), which is how to dry-run a channel.
- With `GOAT_RELEASES_PUBLISH=true`, the nightly schedule publishes a nightly of each new green dev commit, the stable schedule publishes each promotion, and a manual run publishes when its `publish` input is checked.

The nightly's jobs pass their outputs to each other through such drafts, one per hand-off so parallel jobs never upload into the same release, not through Actions artifacts. goat-si is on the free plan, whose 0.5 GB Actions and Packages storage fills quickly and then fails every artifact upload; release assets do not count toward it. Each hand-off is a tar stream split into 256 MiB parts with a manifest of their sizes and SHA-256 hashes, the producer reads back what GitHub stored, and a consumer refuses any part that does not match. The cleanup job deletes the drafts when the run ends. When a job failed or was cancelled it keeps them, so "Re-run failed jobs" re-runs the failed jobs and the jobs that depend on them, reusing the hand-offs the passing jobs staged. A later run deletes kept drafts 72 hours after they were created. The pre-push guard refuses `actions/upload-artifact` and `actions/download-artifact` in both GOAT workflows.

Only the hosted publish job reads the goat-releases App credentials. Publishing is idempotent per tag: identical bytes count as already published, and different bytes fail the run rather than replacing a release that users may already have.

### Stable release highlights

A stable release lists up to five merged features, fixes, or performance changes since the previous stable build, above the download table. The publisher uses the two built source commits and recognizes conventional squash and merge PR titles. Features come first. If the previous build or its changes cannot be determined, the download inventory still publishes. Nightlies keep the inventory alone.

For a manual stable promotion, the optional `highlights` workflow input replaces the generated text. Enter one plain-text change per line. The distribution release and its source-repository mirror use the same input.
