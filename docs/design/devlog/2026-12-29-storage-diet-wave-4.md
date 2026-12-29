# Storage diet, wave 4: what the build output cleanup did not see

## Goal

Find out why the automatic cleanup of 2026-12-25 (2026-12-25-storage-diet-pen-wide.md) left a busy Mac with 135 GB of
worktrees and 33 GB of provider data, and close the gaps that are proven.

## Baseline & Audit Evidence

Base 3c6c14ae (origin/goat2). Sizes were read on one busy Mac on 2026-12-28 with a script that only reads.
GB = 10^9 bytes. "Frees" is what removing the files gives back: "du" counts APFS copies once per copy.

| Worktrees (89) | du | Frees |
|---|---|---|
| source and other | 40.6 | 40.1 |
| target/, other folders (custom profiles, tools) | 11.9 | 9.0 |
| .build (SwiftPM) | 8.5 | 8.5 |
| node_modules | 57.6 | 6.6 |
| target/debug | 14.2 | 6.5 |
| target/(other)/debug | 7.9 | 5.8 |
| Gradle build | 2.5 | 2.5 |
| Pods, dist, target/release, .gradle | 3.7 | 3.4 |
| all | 146.9 | 82.4 |

The cleanup had run an hour before and knew 8 outputs with 1.18 GB together.

Provider profile: 35 GB. conversations/ 19.3, brain logs 5.9, steps 5.0, tasks 2.6, messages 1.0, the rest 1.2. 2,195
conversations with 26.3 GB had no change for a week.

### What held

Agent temp, caches and logs, packing of idle threads, the seven days of the trash (one entry), the preview of whole
worktrees (15 entries, each inside its window). Settings were at their defaults, so nothing was switched off.

### Findings

| # | Finding | Proof |
|---|---|---|
| F1 | Finished programs stay after a cleanup, about 1 GB per worktree, and are never found again. remove.rs took only files that share an inode with one in deps/. Cargo 1.95 copies them on macOS (cargo-util/src/paths.rs:642) | 3 worktrees |
| F2 | A target folder inside target/ is missed (target/check, 4.2 GB): producers.rs asked for a "-" in its name | 1 worktree |
| F3 | Profiles with another name than debug are missed (release-mobile) | 3 worktrees |
| F4 | The layout of Swift 6 (.build/out) is missed, and a build system's own database kept what was found | 2 worktrees |
| F5 | Copies of each other free 0 bytes each on APFS, so a build of them "would free too little" for ever | 1 worktree |
| F6 | Memory, heat or stalls hold both cleanups back without an end, also on a full disk | code only |
| F7 | An agent's conversation that only another conversation names keeps its tool output for ever | code, size not measured |
| F8 | Nobody can tell why a worktree is left alone: the reason was in memory only | 5 worktrees past their preview |

## Decisions

- **F1** A debug profile goes with the programs at the paths Cargo writes to (packages.rs). The names come from the tracked
  manifests of the packages that build there: programs, and libraries of the kinds the manifest asks for. The next build of
  the package writes over exactly these files. Every other file there stays. Programs an earlier cleanup left are found
  without their parts.
- **F2** A folder in target/ with its own CACHEDIR.TAG is a target folder, one level deep, with its platforms.
- **F3** Changes D3 of the earlier entry, approved by the coordinating thread on 2026-12-28. Of any profile but debug only
  deps, build, .fingerprint and incremental go, after three idle days whatever the sizes. Finished programs and examples
  stay with what belongs to them: a folder with a .dSYM, .dwo or .dwp, or with debug info in its object files (Cargo's
  default on macOS); a library a build script made; and deps/ when some package is a "dylib", asks for debug info of single
  packages, or has a manifest that cannot be read.
- **F4** .build/out goes when Products holds debug builds only. Databases of the build system and of the source index are
  the tool's own. Any other database keeps the part. The 24 hours for tools without a known lock stay.
- **F5** Whether an output is worth removing is decided by the blocks its files take up. The report still says what each
  file alone frees, so it can be lower than what the disk gains.
- **F6** Build output: at most an hour of looks held back, none on a low disk. Provider cleanup: at most four hours, 40
  minutes on a low disk. A low disk now counts beside any other reason.
- **F7** After a week without use such a conversation gives back the files a thread's own conversation already gives back.
  Its database, messages, uploads and short transcript stay. Not when a person asked: that approval covers other things.
  The look for names runs once a day. The passes after it go on with what it found.
- **F8** One host log line per pass counts the worktrees left alone by reason. One more names each worktree that was due and
  stayed, with the reason.

## Not changed, and why

- 46 worktrees with commits on no remote stay. After a squash merge that is common, and telling it apart needs its own work.
- Conversation databases (19.3 GB) stay: without them a thread cannot go on.
- Output of a worktree in use never goes. One such target/ of 32 GB can still fill a small disk.
- Gradle build/, Pods, dist and node_modules: a tracked file does not prove who made what is in them. They go with the worktree.
- search.sqlite and the usage ledger belong to other lanes. checkpoints/shadow (0.7 GB) has no limit of its own yet.

## Code review round 1 (fresh Opus 5.6 high): GO-WITH-FIXES, 0 P0, 1 P1

| Finding | Resolution |
|---|---|
| P1-1 debug info of a release without a .dSYM was deleted | F3 above; test with Mach-O object files, .dwo and .dwp |
| P2-1, P2-2 finished examples, and libraries a kept program loads | F3 above, tested |
| P2-3 names Cargo does not write | packages.rs: explicit paths, autobins, crate-type, excluded packages, nested workspaces |
| P2-4 trimming started over each day, and read every thread for entries past the time limit | the list is kept between passes; no reading past the limit |
| P3-1 a manifest in a merge conflict counted three times (older code) | each manifest once |
| P3-2, P3-3 a build during the reading, an unreadable database folder | change times are compared again after the rename; unreadable keeps it |
| P3-4, P3-5 test gaps, a stale count | tests for a low disk, a live host and a thread that takes a conversation up; no counts here |

## Code review round 2 (same reviewer, 5f68d738): PASS, 0 P0, 0 P1

Its findings were fixed after that verdict, each with a test that failed before. No review ran after these last fixes.

| Finding | Resolution |
|---|---|
| P2-1 an example built alone has debug info in examples/ and in deps/ | debug info in examples/ keeps deps/, and so does "debug" for single packages |
| P3-1 a "dylib" outside the workspace, a manifest that cannot be read | every tracked manifest counts, and an unreadable one keeps deps/ |
| P3-2 a manifest that is no member of the workspace | only members and what they take from folders count |
| P3-3 the list of named conversations was not always saved | saved whenever the names were read. It is still lost with a restart, which only delays |

## Verification Proofs

- Red on 3c6c14ae: the layout and provider tests failed, each for its finding, except the one that guards a Swift release. The
  tests for the review findings failed before their fixes, except guards for behaviour that was already right.
- macOS 26.6 with Cargo 1.95 and kache, on e912d3e8 (merged with goat2 at 0b50a9fc): 59 provider and 55 build output tests
  pass, the ones for APFS copies and for debug info in object files included. Clippy and the ratchets pass. The host tests
  need TMPDIR outside /private/var, where a project folder is refused; they fail the same way without this change.
- Green: see the pull request text for the exact counts of the final head.
- A project built by real Cargo on Linux: 101,576,704 bytes before, 663,552 after, 100,720,640 reported. Its release build stays,
  git status is the same, and "cargo run" builds again.

## Open Gaps

- NOT RUN: a removal on live data. The savings on the measured Mac are not known until its next passes.
- F6 was not seen on a live machine. F7 was not measured on its own.
- Why the 5 worktrees past their preview stayed is not known yet. The new log line will say it.
