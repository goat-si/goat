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
