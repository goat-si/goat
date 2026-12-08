# Machine setup

`scripts/dev-machine-check.sh` reports what a build machine lacks; it never changes anything. The product and CI
build without kache; kache only makes lane machines faster.

## kache (2.4.0 or newer)

- `~/.cargo/config.toml`: `[build]` `rustc-wrapper = "kache"`, nothing else (no `CARGO_TARGET_DIR`, no incremental).
- `kache config list` keys: `local_max_size` and `auto_recover_min_free_bytes` sized to the disk (for example
  "30GiB" and "40GiB"), `auto_recover_targets = true`, `auto_clean_superseded_executables = 2`,
  `auto_clean_unused_units_days = 3`, `auto_clean_orphaned_targets = true`.
- Install the daemon as a login service with `kache daemon install`. On a machine without a systemd user session (many
  cloud VMs) that fails; the daemon then does not come back after a reboot and exits by itself to reload after any
  config edit. Check and start it after every config edit or restart:

  ```sh
  kache daemon status --json   # daemon_running must be true
  kache daemon start
  ```

## Go

`pen/` and the `goat2-host` seam tests need the Go version pinned in `pen/go.mod`. If a non-login shell does not
find `go`, prefix that one command with the Go bin folder on `PATH`; do not skip the tests.

## Toolchains

Rust, Go, Node and Xcode are installed or upgraded by the machine's owner while no build runs, never from a task.
Global config (`~/.cargo/config.toml`, `~/.npmrc`, kache config) is the owner's; tasks only report what is missing.
