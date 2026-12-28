# Windows sandbox: links and drives that lead to a share

## Goal

On Windows no path the sandbox accepts leads to another computer, whether through a link, a junction or a drive letter that is
mapped to a share. The decision is made without contacting that computer.

## Baseline & Audit Evidence

Baseline 404f735b816931d62677e73c46a451958b9e4c21. These were the two open gaps of
[2026-12-28-windows-hung-windows-browser-start-network-paths.md](./2026-12-28-windows-hung-windows-browser-start-network-paths.md) (#7614).

Read in source:

- crates/goat2-sandbox/src/windows_paths.rs read the text of a path only. A link in an allowed folder and a mapped drive passed.
- crates/goat2-sandbox/src/workspace_protect.rs asked Windows for the real path, which follows the link and signs in to the server.
  When that failed, for example because the server was away, it took the folder above and appended the rest. The link then looked
  like a local path.
- Only the container launcher looked at the resolved path at all. The job mode, program starts, container mounts and folders of
  approvals did not.
- Links that a sandboxed program can plant (".git", ".claude", ".git/objects", a "gitdir:" line) were followed to the server while
  the protection of the workspace was worked out.

## Decisions

- crates/goat2-sandbox/src/windows_links.rs looks at one name at a time, does not follow it, and reads where a link leads as text.
  The first look at a share sends the user's NTLM credentials, so asking Windows for the real path comes too late.
- The walk asks an interface for the disk. The decisions are tested on every system with a made-up disk that records each look.
  The Windows calls are in crates/goat2-sandbox/src/windows_links/system.rs.
- Drives: the name behind the letter decides first (QueryDosDeviceW). A substituted drive is followed to its folder. Accepted is
  only a plain local device whose type Windows gives as removable, fixed, CD or RAM disk.
- Links: symbolic links and junctions are followed. Any other reparse point that stands for another name is refused. Files of
  OneDrive have reparse points that are no links and stay usable.
- A relative link behind a junction or substituted drive that climbs out of it is refused. Windows reads it from the path it came
  by, so the walk could check another file than Windows opens.
- At the end the system is asked under which device it has the path. A network device there is refused as well.
- Whatever cannot be read is refused, and so is a link that leads to nothing. The one exception is a locked local drive: its
  grants are dropped as before.
- The check sits in validate_windows_file_link_target and in the function that finds the real path. The host already calls the
  first one before its own lookups, so those are covered without a change there.
- A credential folder of the user that lies on a share is hidden under its own name and never opened.
- Nothing changes on Linux and macOS.

What people can notice on Windows: a project on a mapped drive, or behind a link to a share, no longer gets a sandbox policy, so
its sandboxed scripts are refused with the reason. A path on a drive that is not there is refused too, because a disconnected
mapped drive looks the same. The same goes for a CD drive without a disc, and for what lies in a folder that cannot be looked into.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| fix/p0-12-win-sandbox-unc-mapped-drive | lane P0-12 | this entry | built on 404f735b81 |

## Verification Proofs

Red first. The walk's tests ran against a version that decides as the baseline does, by text alone: 10 of 10 failed. The Windows tests
ran on the baseline's own code: 7 of 8 failed, and the one for local folders passed. There each of the 15 ways into the crate that the
test tries accepted the path, or went on to use it and failed later for another reason.

| Check, on the final code | Result |
|---|---|
| Linux, cargo test --locked -p goat2-sandbox | 335 passed, 0 failed, 2 ignored (baseline 325, 0, 2) |
| Windows 11 build 26300, not elevated, same command | 196 passed, 1 failed, 2 ignored. The failing test fails on the baseline too: the_program_gets_its_arguments_environment_and_exit_code (0xc0000142 from PowerShell in a container) |
| Windows, tests/windows_links.rs ten times | 10 of 10 green |
| cargo clippy --all-targets -- -D warnings | clean on Linux, on Windows, and for x86_64-pc-windows-gnu from Linux |
| cargo fmt --all -- --check, check-ratchets, check-discipline | pass, no cap changed, 0 findings |
| Windows, goat2-host-projects, on an earlier version of the fix | 154 passed, 3 failed. The same three codex_import tests fail on the baseline |

Contact with the server. The tests name a share on 192.0.2.1, which nobody answers, and a watch looked for connection attempts. On the
baseline it saw Windows try port 445 for 21 s. With the fix it saw none in any run. Opening the share's drive letter right after the
last run was seen again, so the watch still worked.

What the Windows tests do not show: this Windows refuses a junction to a share by itself (error 4392) and contacts nobody, also without
the fix. The native proof of "no contact" is therefore the one for drive letters.

Reviews, all by independent Claude Opus 5.6 reviewers reading the source. The plan: go with fixes, eight P1, all taken up except the one
in Open Gaps 1. The code: three rounds, each PASS without P0 or P1. Their P2 are fixed, the open P3 are below.

NOT RUN: a symbolic link to a share on real Windows, because making one needs a right that the test account does not have (error 1314).
The decision itself is tested with the made-up disk. macOS build and tests. A locked BitLocker drive, a RAM disk, a volume mounted in
a folder, OneDrive files and a real mapped drive on real Windows. The packaged app.

## Open Gaps

1. goat2-host-projects/src/sandbox.rs resolves "<repository>/.git" of the trusted repository after checking only the repository's
   own path. A ".git" there that is a link to a share is still followed. Next step: check that path as well, in a change to that crate.
2. Another program that runs at the same moment can swap a folder for a link between the check and the use. Closing this takes
   file handles that are kept from the check to the use.
3. A program that is started by its bare name is looked for by Windows in the host's own PATH. That search is not checked.
4. A file system that presents a remote store as a local disk is not recognized.
5. A container launch follows every hidden credential file. On a profile with 490 of them one such check took 1.2 to 1.4 s, and a launch
   makes two. The Windows packages carry no launcher yet. Next step: walk shared folders once per launch.
6. A ".claude" or ".git" that is a link to a drive that is not connected refuses the workspace. One to a missing folder does not.
7. A credential folder on a share is compared with the grants under the name in the profile's path as given, not under its long form.
