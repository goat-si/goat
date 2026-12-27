# Cleanup

Only build output goes, and only when it belongs to no live work. Never delete source, `.git`, `node_modules`, the
kache store or the pnpm store, and never `cargo clean` another person's worktree.

## Refresh an old checkout before running scripts from it

```sh
git status --porcelain | grep -q . && { echo "dirty: stop"; exit 1; }
[ "$(git rev-parse --abbrev-ref HEAD)" = goat2 ] || { echo "not on goat2: stop"; exit 1; }
git fetch -q origin goat2 && git merge -q --ff-only origin/goat2
```

Scripts such as `dev-machine-check.sh` and `sweep-lane.sh` enforce the rules of the checkout they run from, so an old
checkout enforces old rules.

## Remove a target folder

A worktree `W` qualifies when all of these hold:

```sh
git -C "$W" status --porcelain                                              # nothing: clean
git ls-remote -q origin "refs/heads/$(git -C "$W" branch --show-current)"   # same SHA as:
git -C "$W" rev-parse HEAD
lsof +D "$W" 2>/dev/null | awk 'NR>1 {print $1, $2}' | sort -u              # nothing: no process inside
find "$W/target" -newermt '-2 hours' -print -quit                           # nothing: unused 2 hours
```

Then `kache clean --dry-run "$W"` and `kache clean --yes "$W"` (pass the folder that holds `target/`). A finished
worktree goes whole with `scripts/sweep-lane.sh <worktree>` (dry run), then `--yes`. Use `git ls-remote` to ask
whether a branch is pushed: a checkout that fetches only `goat2` cannot see other branches.

## Remove mobile build output, keep the worktree

`scripts/sweep-lane.sh --build-output` shows what every idle worktree holds in `apps/mobile-ios/.build`,
`apps/mobile-android/app/build` and `apps/mobile-android/.gradle`; `--yes` removes it. Put a worktree path first to
take only that one. Uncommitted work may stay: only folders git ignores go, and a worktree in use is refused.

## Devices

Simulators, emulators and DerivedData follow `AGENTS.md` section 8: reuse the shared devices, delete what a task
created, shut down only what you booted, by UDID (never `shutdown all`), and never erase or shut down the owner's live QA
simulator named there.
