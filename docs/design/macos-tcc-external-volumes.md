# macOS privacy (TCC) on external volumes: one grant per identity, kept across updates (2026-12-07)

A Mac whose GOAT folders live on an external volume (worktrees on a USB SSD) blocked for about 100 minutes after the
nightly.20261207.2 update: opening worktree folders hung until the owner clicked Allow on a macOS prompt. This
document records what macOS does (measured on that Mac, macOS 27.0), which GOAT processes carry which TCC
identity, and the change that keeps every identity stable across updates.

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

1. **hc runs from a stable copy in the data dir** (macOS): `<data_dir>/bin/hc`. The host copies its bundled `hc` there
   when the content differs (APFS clone), checks the digest and moves it over the old one with one rename (R3 keeps a
   running core and holder allowed; R1 keeps the grant). A folder swap is never used for it (R2). The data dir is used
   because the hc core is per user and outlives any one host version, app bundle or service prefix; it must be on
   the internal disk (a disclaimed binary on an external volume hangs in dyld, 2026-12-05), so a data dir under
   `/Volumes` keeps the bundled `hc`. Only the bundled candidate is copied: `GOAT2_HC_BIN` and an `hc` from PATH
   are used as they are. Linux and Windows keep the bundled path (no TCC).
2. **An idle core on another path is moved.** When the host connects to a core whose executable is not the stable copy
   and the core has no live terminals, the host stops it (`server.stop`) and starts it again from the stable copy. A
   core with live terminals is left alone (a stop would end them) and moved at a later idle connect.
3. **hc's own grant is asked for while someone can see it.** After it starts or adopts a core, the host runs one bounded
   probe under the core's identity (`machine.exec` of `/bin/test -d` on the worktrees folder, only when that folder
   resolves onto `/Volumes`). A probe that does not finish in 5 s is shown in host status as a folder not responding,
   with a hint that names `hc` and its path; it clears when a later probe finishes.
4. **The hint names the right setting.** "Full Disk Access" alone sent people to a setting the prompt does not ask
   for; the hint names Files & Folders > Removable Volumes (or Network Volumes) and Full Disk Access as the alternative.
5. Two identities per machine (host and hc) cannot be one: the core must outlive the host to keep terminals across
   host restarts, and once the host is gone R5 makes the core its own responsible process anyway.

## Slices

- S1 (this change): decisions 1, 2 and 4, `crates/goat2-host-terminal` (paths, service) and the host-core hint.
- S2: decision 3 (probe and host-status entry).

## C: checks

- Unit, red first: the stable copy is made, refreshed by rename only when the digest differs, never for `GOAT2_HC_BIN`
  or a PATH hc, refused for a data dir on `/Volumes`; an idle core on another path is stopped and restarted from the
  stable copy, a busy one is kept (fake core answering `server.status` / `server.stop`).
- On the lane Mac: a scratch hc session started from the stable copy, then an update simulated by refreshing the
  copy with another release build while a terminal in that session reads the external volume (expect: Allowed, no
  prompt), and the same with the old layout (expect R2).

## Open

- Orphans (R5): children a stopping host leaves behind become their own responsible process.
- Pen's launcher symlink resolves to a versioned path; harmless today (no project folders), recorded for a later lane.

