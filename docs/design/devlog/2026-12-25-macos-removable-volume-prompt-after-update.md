# macOS asks for removable volume access again after an update

## Goal
A person allows GOAT to use an external disk once. Later app updates, including updates made while work and terminals
run, raise no new macOS prompt and never leave opening a file on that disk waiting.

Status 2026-12-25: the prompt named `chrome-headless-shell`, a test browser stored on the external disk. The host and `hc` keep
their identity across updates. The web test configs now refuse a browser on another disk. No product code changed. Sections marked
"first pass" record what was known before the program name was.

## Result

### Who asks, and why the host's permission does not cover it
- Reported (owner, on the affected machine): the prompt named the headless Chromium shell. Its list of Files and Folders has an own
  `chrome-headless-shell` entry with removable volumes on. This fits the log: on 2026-12-24 22:13:08 a prompt window was prepared in
  the second in which a shell stored on the external disk started.
- Measured (macOS 27.2, shell started under a test host that is its own responsible program, as a launchd service is): the browser,
  its network process and its renderer have the host as responsible process. In the newer of two installed shells (Playwright build
  1255) the **GPU process is its own responsible process**. In build 1223 it is not. The binary contains
  `responsibility_spawnattrs_setdisclaim`. GOAT's own spawns do not use it for browsers.
- Measured (calls traced in that shell): the GPU process opens the executable, `headless_lib_data.pak`, `headless_lib_strings.pak` and
  `icudtl.dat` in the folder the browser is installed in. No process of the browser opened, listed or asked for the folder it was
  started in. The disk of the **browser** matters, the disk of the worktree does not.
- The shell is ad-hoc signed (identifier `headless_shell`, no team). Its designated requirement is its cdhash, so every version is a new
  program to macOS, and a program without a bundle is also keyed by its path, so another copy is one too. One "Allow" covers one copy.

### Why it looked like the update
- Inferred, not proven: an unanswered prompt holds later requests. A restarted host has to ask again for folders it could already
  open, so its requests wait behind the browser's prompt. On 2026-12-24 shells ran from the external disk until 08:49, the host was
  updated at 11:22, its folders did not respond from 11:23, and that ended when a person answered prompts at 13:19.
- The names of the four prompts answered at 13:19 were not recorded.

### Product browser
- Not shown to be involved. GOAT looks for an explicit executable, its own copy in `<data_dir>/tools/chrome-headless-shell`, Playwright's
  cache, then an installed browser. Agent browser profiles and downloads are private folders in the system temp folder, and that
  browser has no crash handler. An HTML preview gets the page from the host as text and a profile folder the host makes
  (`extra_dispatch/html_preview.rs`). The desktop app starts the host in the data dir, launchd starts it in the home folder.
  None of these is a thread's folder. This is read from the code. The product's own runs were not traced.
- It can reach an external disk only when a person puts the data dir, `GOAT2_CHROME_HEADLESS_SHELL_DIR` or `PLAYWRIGHT_BROWSERS_PATH` there.
- No change to its start folder: the measurement shows that the browser does not use it.

### Host and hc
| Program | Path today | Changes with an update? |
|---|---|---|
| launchd host from a managed install | `<prefix>/current/<label>/goat2-host` (`launchd/manager/update.rs`, `stable_install.rs`) | No |
| `hc` core and holder | `<data_dir>/bin/hc` (`terminal/paths.rs` `stable_hc`) | No |
| Host of the desktop app | judged as the app's bundle identifier | No |
| Host registered from a dev build or an app bundle (`--allow-dev-binary` for a cargo folder) | where it is | A dev build does: it is ad-hoc signed |
| `hc` when the data dir is on an external disk, or `GOAT2_HC_BIN` | the bundled or named file | Can change. The host logs the fallback |
| `goat2-pen-rust` started by launchd | `versions/<version>/` | Yes, but it opens no project folders |

- Measured: seven signed Nightlies (20261221.2 to 20261224.3) installed one after another through `stable_install` and `stable_hc`
  in a scratch prefix. In all six updates the bytes changed, the resolved path and the designated requirement stayed, and the new
  file met the previous requirement.
- The list on the affected machine has `goat2-host` five times and `hc` twice. Updates before `d39f110dfb3` (2026-12-05) registered a new
  path each, which can explain them. The photos show no paths or dates, so the origin of each entry is not known.
- R5 in the design does not hold on macOS 27.2 for a program without a bundle either: a browser started after its host had ended was
  still judged as that host (Full Disk Access request).

## Baseline & Audit Evidence
Baseline `e7168acd8a8` (2026-12-25). Earlier work: [the design](../macos-tcc-external-volumes.md), measurements R1-R7.

### First pass: observed on a Mac with macOS 27.2 after a real signed Nightly update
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

### First pass: what this said about the four candidate causes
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
- Coordinator 2026-12-25: no recording of an update, because the program name is known.
- Lane: the fix is on the test side. `apps/web/src/test/testBrowserDisk.ts` refuses a test browser that is not on the startup disk. Every
  Playwright config and the Vitest browser project ask it, and AGENTS.md names the normal cache as the only place.
- Lane: no more tests that raise prompts on shared Macs. One left an unanswered prompt on a screen.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/a1e8fc6e` | removable volume prompt lane | test browser disk check, AGENTS.md, this entry | see the branch (2026-12-25) |

## Verification Proofs
- Before: the two configs tried accepted `PLAYWRIGHT_BROWSERS_PATH` on another disk (`/dev`). After: all 19 Playwright configs and the Vitest
  browser project refuse it, and the unit projects still run.
- `testBrowserDisk.test.ts`: 6 passed. `pnpm check:ratchets`, `pnpm check:frontend` and `scripts/check-discipline.ts` pass.
- `cargo test -p goat2-host-service --lib`: `stable_install` 19 and `launchd` 37 passed. No Rust file changed.
- NOT RUN: a shell on a real external disk, the shell version the product pins (157.0.8103.78), Playwright build 1259 that this
  repository now asks for, the full web and Rust suites, CI, an independent review (no process or sandbox code changed).

## Open Gaps
1. The scripts that start Chromium themselves (`scripts/df1-draft-hero-real-host.mjs` and similar) do not ask the check. AGENTS.md covers them.
2. If the product's data dir is ever supported on an external disk, its browser needs a copy on the startup disk, as `hc` does.
