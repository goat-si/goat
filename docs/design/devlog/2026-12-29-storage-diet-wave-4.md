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

- **F1** A debug profile goes with the programs at the paths Cargo writes to. The names come from the tracked manifests:
  [[bin]], src/main.rs, src/bin, and the library's .a, .rlib, .dylib and .so. The next build writes over exactly these
  files. Every other file there stays. Programs an earlier cleanup left are found without their parts.
- **F2** A folder in target/ with its own CACHEDIR.TAG is a target folder, one level deep, with its platforms.
- **F3** Changes D3 of the earlier entry, approved by the coordinating thread on 2026-12-28. Of any profile but debug only
  deps, build, .fingerprint, incremental and examples go, after three idle days whatever the sizes. The finished programs
  stay, and so does a deps/ that holds a .dSYM.
- **F4** .build/out goes when Products holds debug builds only. Databases of the build system and of the source index are
  the tool's own. Any other database keeps the part. The 24 hours for tools without a known lock stay.
- **F5** Whether an output is worth removing is decided by the blocks its files take up. The report still says what each
  file alone frees, so it can be lower than what the disk gains.
- **F6** Build output: at most an hour of looks held back, none on a low disk. Provider cleanup: at most four hours, 40
  minutes on a low disk. A low disk now counts beside any other reason.
- **F7** After a week without use such a conversation gives back the files a thread's own conversation already gives back.
  Its database, messages, uploads and short transcript stay. Not when a person asked: that approval covers other things.
- **F8** One host log line per pass counts the worktrees left alone by reason. One more names each worktree that was due and
  stayed, with the reason.

## Not changed, and why

- 46 worktrees with commits on no remote stay. After a squash merge that is common, and telling it apart needs its own work.
- Conversation databases (19.3 GB) stay: without them a thread cannot go on.
- Output of a worktree in use never goes. One such target/ of 32 GB can still fill a small disk.
- Gradle build/, Pods, dist and node_modules: a tracked file does not prove who made what is in them. They go with the worktree.
- search.sqlite and the usage ledger belong to other lanes. checkpoints/shadow (0.7 GB) has no limit of its own yet.

## Verification Proofs

- Red on 3c6c14ae: 7 of 8 layout tests and 2 provider tests failed, each for its finding. The eighth guards a Swift release.
- Green: see the pull request text for the exact counts of the final head.
- A project built by real Cargo on Linux: 101,576,704 bytes before, 663,552 after, 100,720,640 reported. Its release build stays,
  git status is the same, and "cargo run" builds again.

## Open Gaps

- NOT RUN: a removal on live data. The savings on the measured Mac are not known until its next passes.
- F6 was not seen on a live machine. F7 was not measured on its own.
- Why the 5 worktrees past their preview stayed is not known yet. The new log line will say it.
