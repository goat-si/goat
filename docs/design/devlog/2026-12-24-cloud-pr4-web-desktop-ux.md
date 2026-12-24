# Cloud agents on web and desktop (Cloud-PR-4 of 5)

## Goal
A person starts an agent on a provider's cloud from the new-thread composer, sees before sending whether the chosen account reaches
the repository, follows and controls the session from the sidebar, and hands local work over after seeing exactly which files leave
the machine. Nothing they look at wakes a sleeping cloud machine.

Work class C4: a handoff publishes local files to a Git remote and a start can cost money. Branch
`feat/cloud-agents-pr4-web-desktop-ux` into `goat2`.

## Baseline & Audit Evidence
Baseline `2634dfb3097` (2026-12-24), which contains #7212 (`1fbf6b871e4`). Observed by reading code there.

- One host command, `cloud_agent`, carries `overview`, `preflight`, `invalidatePreflight`, `sessions`, `session`, `spawn` and `control`
  (`crates/goat2-contracts/src/cloud_agent.rs`). The task text says `cloud.preflight`. The wire op is `cloud_agent {kind: "preflight"}`.
- `host_status.cloudAgents` is sent only when a build has a working driver. All five drivers still refuse, so this surface stays hidden
  on a real host until Cloud-PR-2 or Cloud-PR-3 lands.
- A session is not a thread: it has no `ThreadCard` and no log (foundation decision 15). There is no push feed for sessions.
- The lifecycle has ten values: the eight of the spec plus `submitting` and `unknown`.
- `git_run_action` with `featureBranch` runs `git checkout -b` in the person's folder and only with a commit action
  (`crates/goat2-host-forge/src/forge/git_actions/stacked.rs:166-196`, `stacked/admission.rs:52-58`). A handoff therefore moves the folder to the new branch.
- Git status lists a new folder as one path that ends in `/` (`crates/goat2-host-forge/src/forge/git_actions/status.rs:447`), and the commit adds everything in it
  (`stacked/commit.rs:250-260`). `workspace_list_entries` lists a folder and marks ignored entries.
- A project's address prefers `upstream` over `origin`, and a new branch is pushed to `origin` unless Git is set up otherwise. In a fork the two differ.
- `isSensitiveLocalFilePath` (`packages/goat2-client/src/composerAttachmentPolicy.ts:222`) already names credential files, with `.env.example` allowed.
- `ThreadColumn.tsx` has exactly 1000 lines and `ThreadSidebarList.tsx` 994. The ceiling is 1000 with no exceptions.
- `TimelineEnvironmentRows.tsx` renders nothing. `placeCloudRunCard` already places a `cloud-run` row when the timeline gets a `cloudRun` card.
- `catalogMeta.ts` knows Claude, Cursor and Devin Cloud, and says "Cloud runs come in a later GOAT 2 release".

## Decisions
1. **Everything new lives in `apps/web/src/cloud-agents/`.** Pure rules (gate, lifecycle, controls, handoff plan, spawn input) are plain modules with
   unit tests. Screens are deferred chunks, and the strings are one lazy catalog group, so the first frame gains only the flag watch and mount points.
2. **The control is one `Cloud` dropdown at the end of the composer's second row.** No existing control moves. It shows only with
   `host_status.cloudAgents` and one provider with `available: true`. It is off for every new draft, because a start can cost money.
3. **A target is (holder machine, provider, account).** The picker lists every account of this machine, and of other online machines once it is open.
   An account that is closed or has no credential is listed, cannot be picked and says why. One at its limit can be picked by a person, as for a
   thread. No code path picks a closed, paused or cooling account: a default needs `selectedInstanceId`, state `ready` and health without a cooldown.
4. **Preflight runs when an account is picked**, when the project or branch changes while one is picked, and on "Check again" (`refresh`). Never on mount
   and never for all accounts. Coming back to the window after opening a provider's page sends `window_focused` and checks again.
5. **What each answer means for Send:**

   | Answer | Send | Actions |
   |---|---|---|
   | `accessible` | starts | |
   | `reauth_or_install_needed` | blocked | Open the provider's page, check again, switch account |
   | `sso_authorization_required` | blocked | Authorize, check again, switch account |
   | `org_mismatch_or_restricted` | blocked | Switch account, open the page, check again |
   | `no_github_remote` | blocked | Start without the repository |
   | `branch_not_on_remote` | opens the handoff | Review and push |
   | `scratch_only` | blocked until accepted | Start without the repository |
   | `unknown_unverified` and values this version does not know | starts after a second, explicit confirmation | Check again, start anyway |
   | no account | blocked | Connect the provider |

   Each `suggestedAlternatives[]` entry is one button that switches to it. It names repositories it would not reach.
   Page addresses are opened only when they are https without user info. While a check runs, failed or belongs to another account, repository or branch, Send starts
   nothing. The panel says whether the repository is public. The repository asked about is `origin` when the project has one, else the project's own remote.
6. **Spawn controls come only from `CloudAgentCapabilities`.** Operating system, machine, model and effort are the strings the host sent. Model, machine,
   system and limit rows always hold their place (PHIL-04). One a provider does not support is dimmed and says the provider decides.
   A choice the current capabilities do not list is dropped before a start. The limit is typed in US dollars and sent in cents.
7. **Antigravity shows one advisory:** it works with a personal Gemini API key, and its use is billed to that key.
8. **One start, one key.** The key and a fingerprint of the request are stored on this device before a start goes out, so they survive a reload. The same request goes out
   again with the same key. The key is dropped after a success or a refusal that proves nothing started. A conflict, an internal error, a timeout and a lost connection prove
   nothing. While such a start is open, any other start needs "Start another", which says that it can cost money twice. A message keeps its key after a lost answer. Sleep, wake,
   keep awake, stop and a new limit end in the same place when they run twice, so each press has its own key and a person can always stop a session. A cloud request
   waits 45 seconds, longer than the host and a peer call.
9. **Reading never wakes.** Opening a session sends `session {id}` without `refresh` unless it is booting, running or submitting. The list polls the host's own
   book and refreshes only active sessions, at most five, every 30 seconds and only in a visible window. Only a pressed Wake button, "Wake and send" or
   "Raise limit and resume" sends a step that can start a machine.
   A message the host refuses with `would_wake` offers "Wake and send" and is never sent again by itself. A sleeping session whose provider has no direct wake offers only that.
10. **Each step is shown with its reverse:** Sleep and Wake, Keep awake and Stop keeping awake, limit reached and "Raise limit and resume". Stop has no reverse
    and asks first. Steps the provider does not support are not offered.
11. **Status is text plus a neutral glyph.** Danger color only for `failed`, the needs-you signal for `waiting_input`, `budget_paused` and `unknown`.
    A ready pull request, a sleeping and an expired session stay quiet.
12. **Handoff.** The dialog opens when the chosen account reaches the repository and the folder has work the remote lacks. A clean start never drops local changes silently: the
    dialog offers "Start without these changes" too.
    - It shows the account, whether the repository is public, the branch `goat-handoff/<slug>-<id>` and every changed file with its line counts.
    - A new folder is listed file by file through `workspace_list_entries`, without ignored entries. Only single file paths are ever sent. A folder that cannot be listed in full, or has
      more than 500 files, is shown, cannot be selected and says why.
    - Files that look like secrets come first and start unselected. Including one needs its own confirmation.
    - Commits that are not on the remote go along. Their files cannot be listed without a thread, so the dialog says how many there are, or that the number is not known when the branch
      has no upstream, and needs a separate confirmation that they hold no secrets.
    - Order: check the account, commit and push, check that the push reached this branch on the expected remote, check the account against the new branch, start. Nothing starts when a step
      fails.
    - (Replaced after round 3, see Code Review.) Trying again reads `git_status` first and goes on from there: the branch exists, so commit without making it, or the commit exists, so only push. The first branch is remembered before the
      first write.
    - The folder ends up on the new branch. "Switch back to <branch>" first names the files that leave the folder and says that they and the remote branch stay. When Git refuses, its reason is shown.
13. **The composer sends text only.** Attachments, thread references and secrets cannot reach a provider's cloud, so a cloud start with them is refused before anything is
    sent, and the draft stays.
14. **A session opens in a dialog from the sidebar's Cloud section.** A route of its own needs the workspace shell, which is outside this change. DESIGN.md 4.3 fixes the order Pinned, Priority,
    Threads. The task asks for a cloud grouping, so the section comes after Threads, shows only while sessions exist, and DESIGN.md gets that line.
    The section groups by what needs a person, what works and the rest, and filters by provider when there are two.
15. **"Continue in the cloud" in a thread's menu** opens the handoff for that thread's folder. The thread then shows the session as its `cloud-run` row, which never
    replaces the thread's own working rows. The link between
    thread and session is kept on this device, because the contract has no field for it.
16. **`cursorCloud`** has no driver. It appears with the same controls as soon as an overview lists it as available.

## File map
| Path | Change |
|---|---|
| `apps/web/src/cloud-agents/**` | new: rules, stores, control, panel, handoff, session dialog, sidebar section, timeline card, tests |
| `apps/web/src/NewThreadToolbar.tsx` | mounts the control before `trailing` |
| `apps/web/src/threads/thread-mode/ThreadColumn.tsx` | one branch before a local start, net zero lines |
| `apps/web/src/sidebar/ThreadSidebarList.tsx`, `sidebar/threadMenu.ts` | section mount, menu entry |
| `apps/web/src/components/chat/TimelineEnvironmentRows.tsx`, `timeline/V1ThreadTimeline.tsx` | cloud-run row, its card |
| `apps/web/v1-lift-manifest.json` | lists the new components, because Tailwind reads only listed files |
| `DESIGN.md` | section 4.3 names the Cloud section |
| `apps/web/src/i18n/**` | `cloudAgents.json` in 9 languages, group and core list |
| `apps/web/src/host/**` (demo host only) | serves `cloud_agent` for tests and Playwright, off unless a test turns it on |
| `apps/web/e2e/cloud-agents.spec.ts` | light and dark, contrast, wake, handoff |

Out of scope: `crates/**`, `packages/contracts*`, mobile apps, Settings > Providers.

## Verification plan
| Check | Proves |
|---|---|
| `pnpm --filter @goat2/web exec vitest run --project unit src/cloud-agents` | rules 3 to 13, request bodies |
| `playwright test cloud-agents` | the real page in light and dark, AA contrast, zero wake requests, handoff order |
| `pnpm -r typecheck`, `check:ratchets`, `check:i18n`, `check:frontend`, `check:entry-bundle` | repository gates |

Each guard has a test that reaches it: a closed account that `selectedInstanceId` names, a failed push, a secret file, a lost start answer, a sleeping session that is opened,
a choice the capabilities no longer list, an address that is not https, a `.env` inside a new folder, a commit that a hook refused, a push to another remote, a start open across a reload.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/cloud-agents-pr4-web-desktop-ux` | Cloud-PR-4 lane | this entry | ready for the pull request, base `2634dfb3097` (2026-12-24) |

## Plan Audit
Round 1 (independent, `claude-opus-5-6`, 2026-12-24): one P0, five P1, at least eight P2. The delivered report was cut after its eighth P2.
- P0, a `.env` inside a new folder was pushed without a warning: accepted (decision 12).
- P1 unpushed commits, recovery after a failed Git step, the wrong name "reverse" for switching back, two repositories in a fork: accepted (decisions 5 and 12).
- P1 start keys: accepted for starts and messages (decision 8). Declined for wake and a new limit, because running them twice changes nothing.
- P2: a current answer before Send and before a push, public repositories, local changes that are left out, timeouts, `would_wake`, the `cloud-run` row, the section order and the scratch composer: accepted.

Round 2 (last, same auditor): PASS, no P0 or P1. Its P2 are all taken into the build:
- After a final unknown answer the same draft can start another session, and the same message can be sent again, each behind a warning.
- "Start without these changes" shows only when the account reaches the repository and its branch.
- "Raise limit and resume" shows only at the limit and takes only a higher amount.
- New folders are listed from the repository's root. The dialog says that links which leave the folder are not included.
- The control also shows without a project. An account without its API key gets "Add API key". Every session has "Check now", which reads and never wakes.
- With `remote.pushDefault` set, a wrong remote is noticed only after the push. Nothing starts then.
- For Cloud-PR-2 and Cloud-PR-3: `wake` and `raiseBudgetAndResume` have to change nothing when they run twice.

## Build Findings
- Tailwind generated none of the classes that only the new files used, because it reads only the files in the lift manifest. Danger text was black and the
  chosen filter had no background. The files are listed now, and the repository's own web check (check-web-flat) passes.
- All 158 strings were English in the eight other languages. The translation check counts keys only, so it passed. They are translated now, and
  cloudStrings.test.ts fails when a sentence is copied or a placeholder is lost. The translations were written by the lane's model. No native speaker has read them.
- Eight effect hooks were over the frozen ceiling. The reads moved to one keyed store that starts a read when its answer is first shown
  (cloudReads.ts). The ceiling is unchanged.
- The provider names live in cloudProviders.ts. catalogMeta.ts did not have to change.

## Code Review
Round 1 (independent, claude-opus-5-6, on aace9d0a48): one P0 and six P1. All are fixed, each with a test. The unit tests for them failed before the fix.
- P0: a tracked file replaced by a folder was one harmless row, and committing its name added everything in the folder. Every changed path is now looked up on disk, in any
  letter case. One that is a folder, or cannot be looked up, cannot be selected.
- P1, a retry that never left the window dropped the key of an earlier start: an open key now ends only with a success or a refusal by the host that judged the request.
- P1, a typed spending limit could be dropped: nothing starts unless the limit goes along.
- P1, commits counted against another remote or a local branch: that count is unknown now and needs the confirmation.
- P1, the folder could change between the look and the push: the push compares the branch, the commits and the files with what was shown, and asks again when they differ.
- P1, one handoff could take over another's confirmations: an open handoff keeps its place, and each has its own state.
- P1, a proposed account could have reached its limit meanwhile: the accounts are read again before one is proposed.
- P2, all seven are fixed too: text after a failed push, two questions in turn, repositories inside the folder, a way to ask again, what a remote start leaves out, a list that
  overwrote a newer state, and "not here any more" while still reading.

Round 2 (last, same reviewer, on 05a317b8ce): the P0 and five of the six P1 were confirmed fixed. Three new P1, all in the fixes of round 1, all reproduced with real Git and fixed:
- After a refused hook, a commit made by hand passed for the handoff's own and could carry a file that was left out. A later try now goes on only from the exact state the failed step
  left (resumeHandoff). Anything else is shown again and needs its confirmations again.
- A folder replaced by a file or a link was refused as "changed" on every try. Its name now covers the files that were in it, because Git refuses names beyond a link.
- Files past 200 folders were shown as "may be a folder now", differently on each read. That limit is gone, because the changed files already bound the listings.
- Found while testing this: a left-out file amended into the last commit kept the number of commits, so it was not noticed. Every listed file has to be there still.
- P2, all three fixed: files Git left out are not proposed again, a start refused for its rate ends its key, and only accounts of this machine are proposed.
cloudHandoff.git.test.ts runs these sequences against real Git with the host's staging arguments. No third round was held, because the repository allows two.

Round 3 (independent, ordered by the origin thread, on 91e99fe1d4): no P0, three P1. All were reproduced here first with tests that failed, then fixed:
- A file unticked after a step that never began was still pushed, because the first choice was kept for the retry. A choice is not kept any more: the list on screen is what goes out.
- The state after a failure was taken as seen, so a commit someone made in between went along. Now only one thing is tried again without another look: the push of the handoff's own
  commit. Its id comes from the host's answer to the failed step, and the branch has to be at exactly that id, so an amended commit is noticed too. After any other failure, a refused
  commit included, the folder is shown again and commits need their confirmation again.
- Switching back and trying again could run together, and the retry could commit on main. In the dialog one excludes the other. Below it, every commit now goes on a branch that does
  not exist yet, made in the same host step under the repository lock. No commit can land on an existing branch, whatever moves the folder. git_run_action has no expectedBranch.
- Cost of this: each new look after a failure uses a new branch name, so a refused commit leaves an empty local goat-handoff branch behind.

Round 4 (same origin, on 5f036e53a5): the three fixes were confirmed, with one P1 left. Looking again after a refused commit ticked every file that is not a secret, also one the person
had unticked, and the next try pushed it. The dialog now remembers what was left out until a person ticks it. Two browser tests failed before the fix.

What stays open: git_status has no commit id. Before the first push, an amend that adds a file nobody saw to commits that were already waiting, and were confirmed by their number, keeps
that number and is not noticed. An id in git_status, or an expected head in git_run_action, would close this and the next one.

What also stays open: between the last look and the commit there are milliseconds in which a folder can still change. Only the host can close that gap.

## Verification Proofs
On the final code merged with goat2 at e63a9752aa, 2026-12-24, Linux:
- Web unit project: 10588 passed on 2e01793cc3, 3 skipped, 0 failed. 87 of them are in src/cloud-agents, some against real Git.
- Playwright cloud-agents: 17 passed. Light and dark are both covered, with the contrast check on every screen that is captured.
- Web typecheck, check:ratchets, check:i18n (9 languages, 0 problems), check:frontend, check-web-flat, check:entry-bundle: pass. No ceiling was raised.
- NOT RUN: Rust tests (no Rust file changed), the packaged desktop app, a screen reader, live IME input, a real cloud provider.

## Open Gaps
- The fix for the fourth review round waits for its review.
- No real provider has been used, because no driver works yet. Every proof here uses the demo host.
- The planning step of the loop asks for an architect consultation as well. It was skipped, because an independent plan audit covers the same plan.
