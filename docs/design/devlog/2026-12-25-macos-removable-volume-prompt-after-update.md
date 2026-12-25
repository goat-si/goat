# macOS asks for removable volume access again after an update

## Goal
A person allows GOAT to use an external disk once. Later app updates, including updates made while work and terminals
run, raise no new macOS prompt and never leave opening a file on that disk waiting.

Status 2026-12-25: the cause is **not confirmed**. No product code has changed.

## Baseline & Audit Evidence
Baseline `e7168acd8a8` (2026-12-25). Earlier work: [the design](../macos-tcc-external-volumes.md), measurements R1-R7.

### Observed on a Mac with macOS 27.2 after a real signed Nightly update
- The update ran while work was running and kept the host (`HostSupervisor.releaseForUpdate`,
  `apps/desktop/src/hostSupervisor.ts`). The new app attached to it and reported "update needed".
- The kept host still ran the executable of the replaced bundle, which had been deleted: `proc_pidpath` answered
  ENOENT. Its responsible pid was its own pid, no longer the app's.
- After the update tccd judged `node` processes as the app (`si.goat.goat2.nightly`), and answered "Allowed (User
  Consent)" for the Desktop, Documents and Downloads folders. Those processes had exited before their parents could be
  checked, so this does not prove that they came from the kept host.

### Observed with a test app, host and tool (ad-hoc signed, own identifiers)
The test app was started as its own responsible process. It started a host, which started one tool per stage. Two
launch modes were compared, a normal spawn and a spawn that disclaims responsibility.

| Stage | Responsible pid, normal spawn | Responsible pid, disclaimed host |
|---|---|---|
| App running | app, for host and tool | host, for host and tool |
| App quit | each process itself | host |
| Bundle exchanged | each process itself | host |
| Old bundle deleted, new tool started | each process itself | host |

- The responsible pid does not tell which identity tccd uses. On macOS 26.6.2 and 27.0, with a normal spawn, tccd still
  judged the host and its tools as the app's bundle identifier after the app had quit and after the exchange (Full
  Disk Access requests, `responsible_path` in tccd's log).
- After the old bundle was deleted, a tool started by the normally spawned host was still judged as the app. No verdict
  was logged for the host itself, and tccd logged one "Failed to create Attribution Chain".
- With a disclaimed host there were two such failures and no verdict for the host or its tool. Disclaiming the host
  alone therefore does not fix a deleted executable.

### What this says about the four candidate causes
| Candidate | State |
|---|---|
| Programs that outlive the host prompt under their own names | Not shown. The identity results above speak against it for children of a kept host. R5 in the design needs a new measurement. |
| The host runs from a moved or deleted path | The state is real and was observed. That it raises the prompt is not shown. R4 predicts a denial without a prompt. |
| An old `hc` core or holder keeps an earlier path | Not measured. |
| The responsible process changes across the update | The pid change is real. The identity tccd used did not change in the requests above. |

### Method limits
### Records of the affected machine (read only, 2026-12-25)
The owner allowed reading the system log and process list of the machine that has the external disk (macOS 27.0). It
runs no desktop app. launchd runs the host from `<prefix>/current/<label>/goat2-host` and the worktrees folder is a
link to the external disk. All times are local.

- The host in `current`, the one in `previous`, and the three versions kept there have the same designated requirement
  (identifier `goat2-host`, release team). `hc` in the data dir and in those versions also share one requirement.
- The host and `hc` are each their own responsible process. The host's children are attributed to the host.
- 2026-12-24 11:22: the host was updated. From 11:23 its log reports worktree folders that do not respond, last at
  13:14. At 13:19:47-13:19:50 a person clicked four buttons in macOS prompts. At 13:19:47 sandboxd got one "access
  request result was 1". In the next three minutes it logged about 2,400 failed removable volume requests ("Failed to
  create Attribution Chain" or no answer), which fits a queue of requests whose programs had ended.
- Those are the only clicks in macOS prompts in the kept log, which starts on 2026-12-13.
- Three updates followed (2026-12-24 15:58, 2026-12-25 00:46 and 07:34) and no click was logged after any of them.
- After the 00:46 and 07:34 updates, folders did not respond for about 18 minutes and then stopped being reported without
  a click. Most folders timed out once, one after another. The same pattern followed three updates on 2026-12-18 and
  2026-12-19. This looks like a slow first check of each folder. That is inferred, not measured, and it means "folder not
  responding" in the host log is not proof of a prompt.
- 2026-12-24 22:13:08: macOS prepared a prompt window in the same second that a headless test browser stored on the
  external disk started. It closed at 23:58:56. The host had not been updated since 15:58. The program it named was not
  recorded.

Not proven: which program the four prompts at 13:19 named. tccd's own lines from that time are gone, the kernel's denial
lines are gone, and the permission database could not be read (the user one was refused, the system one did not answer
and the read was ended). An unanswered prompt of any program holds later requests, so the host may have waited behind
another program's prompt. The age of sandboxd's threads cannot settle it, because it reuses them for hours.

### Method limits
- No `kTCCServiceSystemPolicyRemovableVolumes` request was captured. No Mac used had an external disk attached.
- A mounted disk image raised no TCC request, so it cannot stand in for an external disk.
- Full Disk Access denials are cached per identity, so repeated opens of protected folders do not show later stages.
- A loopback WebDAV volume does raise `kTCCServiceSystemPolicyNetworkVolumes` and a prompt. Prompts queue: the first
  unanswered one holds every later request, so a run that shows one prompt says nothing about its later stages.
- tccd's detailed log covered about five minutes on the Mac used. It must be recorded while the update runs.

### Reference material (Apple)
- Apple staff say the algorithm that picks the responsible code is undocumented and may change
  ([forum thread 756510](https://developer.apple.com/forums/thread/756510)).
- Apple staff say Full Disk Access removes the need for Files and Folders > Removable Volumes
  ([forum thread 718525](https://developer.apple.com/forums/thread/718525), 2022). Not tested here on macOS 26 or 27.
- `SystemPolicyRemovableVolumes` is a supported privacy profile key and can be set to allow, but the profile must come
  from a device management service
  ([deployment guide](https://support.apple.com/guide/deployment/privacy-preferences-policy-control-payload-dep38df53c2a/web)).
- Code without a stable designated requirement loses its grant between versions
  ([TN3127](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements)). Dev builds are
  ad-hoc signed.

## Decisions
- Lane: no fix before a removable volume request is captured with its identity and verdict. The brief forbids a fix
  based on a guess, and the identity results above contradict the first explanation.
- Lane: no more tests that raise prompts on shared Macs. One left an unanswered prompt on a screen.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/a1e8fc6e` | removable volume prompt lane | this entry | local commit, not pushed (2026-12-25) |

## Verification Proofs
- Responsible pid table: test app on macOS 27.2.
- Identity after quit, exchange and deletion: test app on macOS 26.6.2 and 27.0.
- NOT RUN: a removable volume request, two updates in a row with signed builds, a regression test, `cargo test`,
  Clippy, format, independent plan audit and code review.

## Open Gaps
1. Which program name the prompt showed, and on which Mac. Asked the owner on 2026-12-25.
   The machine is known now. The program name is still missing.
2. A recording of tccd and sandboxd on that machine, from before an update until the first folder checks are done:
   `log stream --style compact --level debug --predicate 'process == "tccd" OR process == "sandboxd"'`.
   Run it over a remote shell and store it on the recording side, so nothing is installed there and the reader ends with
   the connection. Keep only the service, identity, `responsible_path`, `binary_path` and verdict. It needs its own
   approval. If no prompt appears, it shows only that the present grants survived.
3. Whether the kept host itself can still open files on an allowed external disk after its bundle is deleted. If it
   cannot, the bundle must stay until that host ends, or the host must run from a copy that updates do not delete.
4. R5 in the design, measured again with a bundled app as the responsible process.
