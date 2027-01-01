# macOS privacy (TCC) on external volumes: one grant per identity, kept across updates (2026-12-07)

A Mac whose GOAT folders live on an external volume (worktrees on a USB SSD) blocked for about 100 minutes after the
nightly.20261207.2 update: opening worktree folders hung until the owner clicked Allow on a macOS prompt. This
document records what macOS does (measured on that Mac, macOS 27.0), which GOAT processes carry which TCC
identity, and the change that keeps every identity stable across updates.

> Status 2027-01-02: Pen's `pen/internal` paths below are of the Go node, replaced by `crates/goat2-pen-*` on 2026-12-28 (#7588).

## P: measurements

Method: a release-signed `goat2-host` (Developer ID team U9ATA49N28, identifier `goat2-host`) was started as its own
responsible process (`posix_spawn` with `responsibility_spawnattrs_setdisclaim` and `POSIX_SPAWN_START_SUSPENDED`)
from a path TCC already held a Removable Volumes grant for, the folder was changed while it was suspended, then it
was resumed to read a file on the external volume (`goat2-host status --data-dir <volume folder>`). tccd's own log
(`Handling access request ... binary_path=... Auth Right: ...`) shows which path it judged and the verdict. Paths
already granted were reused so no prompt appeared.

| # | Case | tccd's verdict |
|---|---|---|
| R1 | Grant made for build A at path P; build B (same designated requirement, other content) runs at P | Allowed. A command-line grant is path + designated requirement, not content. |
| R2 | Process running from P; its folder is renamed to Q | Judged at Q (only the first request used a cached P). Q has no grant: prompt and a hang in `open()`. |
| R3 | Process running from P; P is replaced in place by a rename-over with another build of the same identity | Judged at P against the new file: Allowed. |
| R4 | Process running from P; P is deleted | `proc_pidpath` fails, every request answers "Failed to create Attribution Chain from message": an immediate deny (EPERM), no prompt. |
| R5 | A child whose responsible process exits | The child becomes its own responsible process and is judged by its own binary: an Apple binary is denied at once ("Platform binary prompting is Deny"), any other binary prompts and hangs. A live parent keeps it attributed to the parent (control run). |
| R6 | Replacing or moving a binary within about 0.3 s of its exec | syspolicyd's first-run check cannot read it and kills the process ("Terminating process due to Malware rejection"). |
| R7 | Request order | sandboxd asks Full Disk Access (`kTCCServiceSystemPolicyAllFiles`) first, then `kTCCServiceSystemPolicyRemovableVolumes`; the prompt a person sees for an external disk is the Removable Volumes one. |

The 13:26-13:30 burst of about 120,000 "Failed to create Attribution Chain" lines was sandboxd draining queued
requests whose processes had already gone (audit tokens of exited pids, `goat`, `goat2-host` and `git`): each was
a fast deny, not a hang. The hang was the prompt for the stable host path itself, which had no grant yet after the
move to the stable folder; the owner's Allow at 13:37 granted `current/<label>/goat2-host`, and later requests show
"Allowed (User Consent)".

### Added 2026-12-29

A Mac with its worktrees on a USB disk stopped again. Measured from its system log, and with `TCCAccessPreflight` (reads the
saved answer and never asks) on macOS 26.6.2:

| # | Case | Result |
|---|---|---|
| R8 | Which client a grant is saved for | A bare binary: its path. A bare binary with an embedded `Info.plist`: still its path. The main executable of an app bundle: the bundle id. |
| R9 | One prompt left unanswered for 16 hours | Reads of the disk went on for about 6 hours. Then every further request waited in `sandboxd`, which stopped at 64 waiting threads and logged no request until the click. Inferred: 64 is its limit, and reads of the disk by any program hung behind it. |
| R10 | What filled the queue | 41 of the 64 came in 6 minutes, in rounds one minute apart. The log names no process. By their times 42 of the 64 match the host's own folder checks and the git started after them. |

The prompt opened about 15 hours before the update that was first blamed, and the restarts of the days before had no trouble.
Not known: which program and which permission opened it, and why reads first stalled when they did. Those log lines were gone.

## Who carries which identity

| Process | Started by | Responsible process | Path TCC judges | Survives an update? |
|---|---|---|---|---|
| goat2-host (service) | launchd | itself | `<prefix>/current/<label>/goat2-host` | Yes (stable copy, stopped before the swap: `service/launchd.rs` boots it out, then `Staged::activate`). |
| git, shells, provider CLIs, `goat2-pen pipe` children | the host | the host | the host's | Yes while the host lives; orphans fall under R5. |
| herdr-core core (`hc server`) | `hc server start` from the host, which hands it to launchd | itself | the `hc` it was started from | **No.** It outlives the host. Started from `<prefix>/versions/<v>/hc` (before the stable copy) it dies with that version folder (R4); started from `current/<label>/hc` the next swap moves it to `previous/<label>/hc` (R2), and the swap after that deletes it (R4). |
| herdr-core holder (owns the terminal PTYs) | the core, disclaimed (`_HC_RESPONSIBLE_PID`) | itself | the same `hc` | Same as the core; every terminal shell is attributed to it. |
| Pen daemon (`si.goat.goat2.pen`) | launchd, `~/.local/bin/goat2-pen` | itself | the symlink's target `versions/<v>/goat2-pen` | No, but Pen opens only its own state, config and logs (`pen/internal/{state,daemon,cli}`), never project folders: N/A for external volumes. |

On the lane Mac the live core was still the one a nightly.20261205.6 host started (`versions/...20261205.6/hc`).

## Decisions

1. **hc runs from a stable copy in the data dir** (macOS): `<data_dir>/bin/hc`. Each release re-signs `hc`, so its
   bytes change with almost every update while its designated requirement (`dev.herdr.core`, team U9ATA49N28) stays.
   When the host is about to start a core (none answers on the socket), it copies its bundled `hc` there if the
   bytes differ, checks the copy and moves it over the old file with one rename, then starts the core from it
   (`TerminalService::program_to_start`, `paths::stable_hc`). R1 keeps the grant across the refresh. Nothing starts
   from the file while it is replaced: only this data dir's host starts a core from it, and it does so after the
   rename returns, so R6 cannot hit a start. A core that answers is never refreshed under. A holder (or a core that
   stopped answering but still runs) keeps running the old file, which the rename leaves intact and TCC keeps allowing
   (R3, measured under a running holder); the residual is a surviving holder whose own code starts `hc` from that
   path within about 0.3 s of the rename. Leftover staged copies are removed only by their own name pattern
   (`.hc.<32 hex>`). One host
   owns a data dir, and each channel has its own data dir, so two hosts never write the same copy; two channels may
   start the shared default core from their own copies, and hc's own core lock lets one of them win. The data dir must
   be on the startup disk (same device as `/System/Volumes/Data`, whatever symlinks lead there): a program that is
   its own responsible process waits in dyld when it sits on an external volume (2026-12-05), so elsewhere the host
   keeps the bundled `hc` and logs why. Only the bundled candidate is copied: `GOAT2_HC_BIN` and an `hc` from PATH
   are used as they are. Linux and Windows keep the bundled path (no TCC).
2. **A running core is adopted, never stopped.** hc has no stop-if-idle: `server.stop` ends the core and its programs,
   `server.restart` keeps programs but takes only an environment (`rpc.discover` on hc 0.1.22), and a check of
   `live` before a stop races any other client of the shared default session (terra plan review, P1). So the host
   keeps whatever core answers, and the core moves to the stable copy the next time it starts (logout, restart, a
   crash, or `hc server stop` by the person). GOAT never prunes `versions/`, so a core on `versions/<v>/hc` keeps a
   path that is already granted. A core started from `current/<label>/hc` (hosts between the stable-copy release and
   this change) meets R2 at the next update; stopping it once while no terminal runs moves it.
   Amended 2026-12-08 (devlog `2026-12-08-hc-stale-daemon-replace`): a core whose `hello` version is an **older**
   release than the host's pinned `hc` is moved to the host's `hc` with `hc server restart` (never `server.stop`)
   when `server.status`, its holders and `terminal.list` count no running terminal, at most once per host start
   (`TerminalService::adopt_core`). `server restart` keeps running programs in their holder (measured, hc 0.1.21 ->
   0.1.22), so the race above can no longer end a program; the count keeps the restart to a core nobody uses. A
   matching, newer or unversioned core is still adopted as it is.
3. **The hint names the right setting.** "Full Disk Access" alone sent people to a setting the prompt does not ask
   for; the hint names Files & Folders > Removable Volumes (or Network Volumes) and Full Disk Access as the alternative.
4. Two identities per machine (host and hc) cannot be one: the core must outlive the host to keep terminals across
   host restarts, and once the host is gone R5 makes the core its own responsible process anyway. Each needs one grant,
   once.

5. **A blocked disk holds a few of GOAT's folder checks** (2026-12-29). `fs_gate` limited checks per folder, so a disk
   with 30 worktrees could hold 60. Now one volume outside the startup disk holds at most 6 ordinary checks and 8 that a
   person waits for (a message, the checkpoints of its turn, a new worktree, a terminal, a saved file, restoring files).
   Two that hang speak for the whole volume: other folders there answer "not responding" at once. A person's successful
   read opens the volume again for everyone. It gives out new places while the old reads may still hang, so each such
   recovery can add to the number above. A disk mounted again starts fresh. Pull request discovery starts no git after a
   check that hung.
6. **The known background work never makes macOS ask** (2026-12-29). It reads an external volume only when macOS already
   allows it (`external_volume::background_may_read`): the pull request sweeps, repository keys and identities, automatic
   pull, the fork snapshot scan, the adoption of old worktrees, the text of documents for search, the expiry of old
   snapshots, and the automatic worktree and build output cleanups. Only volumes macOS flags as removable
   (`MNT_REMOVABLE`: USB disks, disk images) and network volumes count. The flag was not set on any internal volume of the
   two Macs looked at. An external Thunderbolt disk was not measured. The two cleanups wait as a whole, because leaving
   out one folder would make its worktrees look unused. So a Mac that never allowed a mounted disk with GOAT folders on it
   gets no automatic cleanup until it does.
7. **The service stays a bare binary at a fixed path** (2026-12-29). An app bundle would be kept by its bundle id (R8), but
   changing to one changes the identity: every Mac would be asked once more, and hosts already released refuse a launchd
   definition with a key they do not know. `AssociatedBundleIdentifiers` has the same second problem. A fixed path plus an
   unchanged signature already keeps the grant (R1), so the release checks now refuse a `goat2-host` or `hc` that does not
   meet the requirement macOS saved (`macPrivacyRequirement` in `scripts/release/mac-privacy-identity.ts`).

Callers are covered one by one, and nothing stops new background code from reading a volume without the check. Two known
reads have no check: the one-time scan of setup scripts at the first start (`setup_script/approval.rs`), and the fetch
timer while a window shows a project's Git status (`vcs_broadcaster_loops.rs`).

What this cannot cover: a command an agent runs (`find ~`) counts as `goat2-host` and can still make macOS ask. Full Disk Access for
`goat2-host`, given once, covers that.

## Slices

- S1 (this change): decisions 1-3, `crates/goat2-host-terminal` (paths, service) and the host-core hint.
- S2: hc's pending prompt shown in GOAT. The host's own prompts already are: `fs_gate` (2026-12-05) lists folders whose
  checks time out in `host_status.foldersNotResponding` (907 entries logged during the 2026-12-07 hang). Nothing
  probes under hc's identity, so a terminal shell blocked on hc's prompt is silent. S2 runs one bounded probe through
  the core (`machine.exec`, whose own timeout ends the program and everything it started, measured) after the host
  starts or adopts a core and the worktrees folder is not on the startup disk; requirements from the plan review: a
  status entry that says which identity waits (a host entry means requests fail fast, an hc entry does not), one
  probe at a time with backoff, an error or refusal never counted as granted, and no claim that a headless Mac shows
  the prompt to anyone.

## C: checks

- Unit, red first: a bundled hc starts the core from `<data_dir>/bin/hc` (failed before the change: the core started
  from the bundled path); a chosen hc starts where it is; the copy is made, kept as the same file when the bytes
  match, replaced by one rename when they differ, and leaves no staged files.
- On the lane Mac: a separate hc session (`HC_SESSION`, sockets and state in `/tmp`) whose core runs from the
  production stable path, first grant once, then the copy refreshed with another release build while the core is
  stopped and again in place while a terminal reads the external volume (expect: Allowed, no prompt).

## Open

- Orphans (R5): children a stopping host leaves behind become their own responsible process.
- Pen's launcher symlink resolves to a versioned path; harmless today (no project folders), recorded for a later lane.

