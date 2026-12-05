# goat2_win_ssh_real_openssh

Windows product fix found on a real Windows 11 PC (OpenSSH for Windows 9.5p2, file version 9.5.5.1): GOAT's SSH
pins and jump routes now work with Windows OpenSSH, and GOAT's own SSH files stay private to the person.

## What changed

- GOAT's files in `~/.ssh/goat2-hosts` (pins, confs, the folder) and a `~/.ssh` or `~/.ssh/config` GOAT creates
  get an owner-only protected DACL (`goat2_host_kit::owner_acl`). An existing `~/.ssh/config` keeps its DACL
  (replaced with `ReplaceFileW`).
- Before any ssh or scp GOAT starts (the connector, the probe runner, the install transport, the fleet updater)
  and before any pin is read, `pin::secure_all` checks GOAT's files on handles: a pin or conf another account may
  change is refused (its content may have been replaced, and OpenSSH would stop on it with "Bad permissions"); the
  rest are made owner-only. Files are held (no rename or delete) while the folder is made owner-only, and the folder
  is listed again afterwards; a change in between is refused.
- Jump routes pass only `-o ProxyCommand=...` (GOAT 1 also passed `ProxyJump=none` first, which OpenSSH for
  Windows 9.5.5.1 keeps, dropping the route).

## Trust boundary on Windows (coordinator decision, R2)

GOAT trusts the ACL of the person's profile folder (`%USERPROFILE%`) and the folders above it. It checks
`~/.ssh` (refused when another account than the person, SYSTEM or Administrators may change it; GOAT never changes
the permissions of that folder) and its own files below it. Reason: an account that can rename entries in your
profile folder already controls your shell config, your ssh client config and your PATH, so a check GOAT made
there would protect nothing. Windows OpenSSH draws the same line: it checks the files it reads, not the folders
above them.

## Known limits

- The person's own `~/.ssh/config` with loose permissions is refused by OpenSSH itself; GOAT does not change it.
- `goat2-host-kit` `owner_acl::tests::each_departure_from_the_exact_entry_is_refused` fails on the
  windows-latest runner on base goat2 too (elevated `runneradmin`, new files owned by Administrators); it passes on
  a normal (medium integrity) account.


## Status: parked (delta check on e15c2e5495c5)

The delta review of round 2 found one P1, so the branch is parked under the coordinator's rule; no further code
change on this branch.

- P1: `pin::secure_all_in(None)` (pin.rs:211) takes the home from `config::home_dir` (config.rs:302), which reads
  `HOME` before `USERPROFILE`; host-core's `ssh_connect::default_connector` (ssh_connect.rs:56) builds the
  connector's home the same way. Windows OpenSSH finds `~` from the Windows profile and ignores `HOME`. When the
  two differ (for example `HOME` set by Git Bash), GOAT checks and writes one tree while ssh reads another, so the
  check before ssh can miss the files ssh reads.
- Proposed follow-up (reviewer to coordinator): a fresh lane stacked on this branch that, on Windows, takes the
  home for GOAT's SSH files from the profile folder (`SHGetKnownFolderPath(FOLDERID_Profile)`), the folder Windows
  OpenSSH uses, and fails closed when it cannot be read.


## Follow-up: goat2_win_ssh_profile_home (stacked on this branch)

On Windows every ssh path GOAT uses (the check before each ssh or scp, the connector's home, the fleet backend's
`~/.ssh/config`) now comes from `config::ssh_home_dir`: the token user's
`HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\<SID>\ProfileImagePath`, as OpenSSH for Windows
finds `~` (`contrib/win32/win32compat/pwd.c` `get_passwd`, PowerShell/openssh-portable @ 588d479731d6). `HOME` and
`USERPROFILE` are never read for it; when the value cannot be read GOAT starts no ssh (OpenSSH itself would fall
back to the Windows folder). `config::home_dir` (data dir, update prefix, leases, service) is unchanged.
