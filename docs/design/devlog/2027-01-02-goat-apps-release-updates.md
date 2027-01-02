# Updates of GOAT Apps from GitHub releases

## Goal

A person sees that an installed app has a newer release, reads what it changes, and takes it. GOAT never installs one by
itself. GOAT Canvas moves from a pinned commit to its release file without losing what is stored in it, and the window
can import an app by its release.

## Baseline & Audit Evidence

Baseline `1775cca9437` (2027-01-02). GOAT 1 has no apps, so there is no v1 behaviour to compare.

- Observed: `https://github.com/<owner>/<repo>/releases/latest/download/SHA256SUMS` answers 302, and its `Location` is
  `/releases/download/<tag>/SHA256SUMS`. It counts as no request to the GitHub API. Without a release it answers 404.
- Observed: release `v0.2.0` of `goat-si/goat-canvas` is immutable, its tag is the commit `8cd39cd2e3e1`, and the file
  `goat-canvas-v0.2.0.zip` has the SHA-256 `344dd7019d1c…` in `SHA256SUMS`, in GitHub's digest and when downloaded.
- Inferred from code: no host sends `source.latestSha`, so the update entry of the app menu never shows. If it did, it
  would change the app without asking about text that is not saved.
- Inferred from code: `AppRecord::not_granted` leaves out `bots` and `externalAcp`, which an update can turn off.

## Decisions

| Decision | Why |
|---|---|
| `check_updates` is a request of the window only | Agents already have `preview_release`, and their tool list does not grow |
| One answer per repository, kept for six hours. An error that can pass is kept for the 30 seconds that also limit a forced check, or for as long as GitHub says, up to a day | Opening the Apps page again must not ask GitHub again, and a lost connection must not hide updates for hours |
| The tag is read from the first redirect, and the sums are then read by that tag | The tag and the sums belong to one release, also when another one is published in between |
| GitHub shows nobody the sums: the account of this machine asks for the latest release | Private repositories work, and public ones cost no request of the API |
| The commits GOAT itself offered for an official app are listed once, in `official_apps.json`, for the host and the window | A commit that somebody chose by hand is never replaced, and both sides agree on which those are |
| The same tag with another SHA-256 is a warning and never an offer | The author or somebody else replaced a published file |
| The host says which grants pause (`pausedGrants`), from the same rule that the update applies | The question to the person cannot differ from what happens |
| Only a later release than the one GOAT knows wins over the catalog. For the same or an earlier one, and without an answer, the catalog offers its own | The catalog works without a connection, and GOAT knows the SHA-256 of its own entry |
| State of the checks is in a store of its own beside `GoatAppsStore.ts` | That file is at its size limit |
| `updateDiff` has an `id` over all it says. `update_release` and `install_local` take it, and the host compares it while it holds the app alone | Another window or an agent can change the code, the grants or the connections after somebody read the comparison. The app's revision would also change with a pin or a sidebar row |
| The first answer has to be a redirect to `/<owner>/<repo>/releases/download/<tag>/SHA256SUMS` on github.com. Every hop is on the list of hosts that release files already have, and the sums have at most 64 KiB | GitHub can send a reader elsewhere, for example to sign in. Then, and after 401, 403 and 404, the account of this machine is asked |
| Only a version with a strictly higher SemVer precedence is offered, and a pre-release only to who runs one. The same tag is compared by its SHA-256 before that | A lower or equal version is no update |
| The window takes a preview only when its tag, file and SHA-256 are the offered ones | A release that changed between the check and the preview is another offer |
| The catalog offers its own version only to apps from a listed earlier commit, never from a release, of the same repository, without own changes, and never against a warning or a skip of the host | An entry of the catalog is newer than each listed commit, and the host refuses an older release again |
| A result belongs to one host session and to the exact source of the app it was asked for | An answer for the version before, or for another account, offers nothing |
| A folder that is imported again goes through the same questions as an update | It replaces the app and its open pages too |
| The preview of a folder that is not installed says `isNew`, and the window sends it back. The host refuses when the app came or went meanwhile | Nobody agreed to replace an app, or to install one anew. An older host does not say it, so it is never sent a field that it refuses |
| An import that replaces an installed app asks the open pages to store first, like any update, also for the same code or the same release, and for a folder on an older host | The source or the consent changes, and with it the pages load again. A page of the version before can still be open |
| Once a preview compared the release with an installed app, the window only ever sends an update | An update installs nothing anew when the app was removed meanwhile, on an older host either |
| The comparison of an older host, which lacks the new fields and the `id`, is read for what it says | Updates work there as they did, and the card names the paused grants afterwards |
| The comparison names what the app was installed from, and its `id` covers that. The window takes an offer only when that is the version on its card | Another commit can have the same files. Somebody can choose it while the host downloads the offer, or after |
| The consent for a program ends with an update to other files | Consent is for one exact bundle. The dialog says the program stays off, also when an earlier version comes back |
| What a person agreed to ends with the session of the host it was asked about. It is compared again right before the change | The window can move to another host while a question is open |
| A tag that no preview takes, for example with build metadata, is never offered | The offer would only lead to a refusal |
| One lock per repository. Whoever waits for it takes the answer that came meanwhile. The time GitHub names, for the web and for the API, goes along with the error | Two windows, or a forced and a quiet check, make one request |
| An update to another commit keeps its flow without a preview | A full commit SHA cannot change, and the host turns nothing on with an update, whoever was asked. The card says afterwards what waits for approval |

## Interfaces for the window

- `check_updates {appIds?, force?}` gives `{checkedAtMs, updates: [{appId, state, release?, error?}]}`. `state` is
  `current`, `available`, `digest_changed_warning`, `skipped_custom_pin`, `skipped_remix` or `unknown`. `error` is a code.
- `updateDiff` of `preview_release`, and now of `preview_local` for a folder that is installed, also has
  `addedNetworkOrigins`, `sidecarChanged`, `revokesOwnerAgents` and `pausedGrants`.

## Plan

1. Host: `apps/updates.rs` (rules, cache), `apps/source.rs` (the latest release), `apps/release.rs` (the diff),
   `record.rs` (one rule for the grants after an update, and the full list of what is not granted).
2. Window: `releaseApi.ts`, `updateChecks.ts`, `updateApp.ts` for both kinds of update, `ReleaseUpdateDialog.tsx`, the
   Apps page, the cards, the catalog, the app menu and the import dialog.
3. Proof: unit tests of each rule with a fake GitHub, the HTTP route on the live host, the window in a browser against a
   scratch host with the published Canvas release, and an independent review of the head.

## Open Gaps

- `releases/latest` never names a pre-release. Who runs one is offered the next stable version.
- A repository that was renamed answers with its new name, and its apps stay without an answer until they are imported
  from there.
- An app that a person opened to outside clients although its manifest does not ask for it does not list that grant as
  pending after an update turned it off. The update dialog names it.
- The quiet check is asked for while the Apps page renders, and a microtask runs it once. A page that stays open and
  never renders again does not ask by itself. The ceilings for effects and intervals leave no room for a timer.
- `update_sha` takes no comparison. Another window that chooses a version within the same moment as an agreed update to a
  commit, before this window hears of it, can still lose that choice.
- GitHub answers 404 for a private repository that the account of this machine cannot read. GOAT then says that there is no
  release, and asks again after six hours or when the person does.
- For the account of this machine the shared GitHub client shortens a pause to five minutes before the apps hear of it.
- The import dialog does not keep the keyboard focus inside. It did not before either.
- `install_local` answers with the app as it is when exactly the previewed files are installed already, whatever else was
  sent with them. So a request that is sent again after a lost answer succeeds.

## Verification

An independent review of `dd41ecb38c05` found three P1 and six P2. The three P1 and five of the P2 are fixed: a change of
host while a question is open, the same code from another release, a folder whose app came or went after its preview,
the catalog's own version, the pause GitHub asks for, tags with build metadata, the commit button on apps from a
release, and a limit for each change that holds the pages. The sixth is the quiet check: it now repeats per version,
sooner after an error, and the rest of it is the gap above.

A second review, of `69f8cc483fde`, found three P1 in the import dialog, all fixed: the consent for a program could go to
another host, the same release again could load an open page without asking, and an older host got an install where its
preview had said update. Of its P2 and P3, these are fixed: pages held by a change on the host before, a program called
paused that the person just allowed, the catalog's release hidden behind an older one on GitHub, a failed check shown as
no updates, and a warning that the app's tab did not name. The others are gaps above.

A third review, of `ce65010f3649`, found three P1, all fixed: updates that an older host always refused, a comparison that
left out the installed source, and an app called `constructor` whose open pages were not held. Of its P2, these are fixed: an
install from the catalog when another window installed the app meanwhile, `Up to date` that stayed after a failed check, a
page that did not load again after its program was allowed, and a consent that came back with an earlier version.

A fourth review, of `7dba8fd1a7c5`, found one P1, fixed: a version that somebody chose while the host downloaded the offer
was compared as if the person had seen it.

A fifth review, of `ec20893c9dd5`, found one P1 in updates to another commit: a question that stayed open could move a
version that another window had chosen meanwhile. The window now looks again at what is installed right before it asks the
host. What is left is the gap above.

Against a scratch host with the published Canvas release, in Light and Dark:

- Canvas from the commit `11f297f1e401` was offered `v0.2.0`. The dialog named 8 new and 6 changed tools, and Local Agent
  and Bots as off until they are turned on again.
- After the update the host had the source `github_release`, `v0.2.0` and the SHA-256 `344dd7019d1c…`, with both grants off.
- With another SHA-256 in the scratch database, the card warned about the replaced file and offered nothing.

NOT RUN: the page of an app inside the scratch window, because the host shows artifact pages only to the packaged app
and the default dev port. A private repository against the real GitHub, whose path has tests with a fake account only.
