# Disk cleanup

Rules: goat2 AGENTS.md "Worktrees, disk and caches" (sections 2-7). Clean only when the owner asks or
`scripts/disk-preflight.sh` refused and the owner said to free space. Never touch source, `.git`, `node_modules`,
the kache store or the pnpm store, and never `cargo clean` another lane's worktree.

## 1. Fresh scripts

Work from a GOAT worktree made from `origin/goat2`. If you must run from a long-lived `~/Developer/goat2`, fast-forward
it first, and never on a desk host while that desk is gating or merging there:

```sh
cd ~/Developer/goat2
git status --porcelain | grep -q . && { echo "checkout dirty: report, do not run"; exit 1; }
[ "$(git rev-parse --abbrev-ref HEAD)" = goat2 ] || { echo "not on goat2: report, do not run"; exit 1; }
git fetch -q origin goat2 && git merge -q --ff-only origin/goat2
```

## 2. Pick targets

List candidates: `scripts/sweep-lane.sh --list` (target size, age, merged?) and `kache clean --dry-run`.
For each worktree `W` (the folder that holds `target/`), every check must pass:

```sh
git -C "$W" status --porcelain                                   # prints nothing: clean
git ls-remote -q origin "refs/heads/$(git -C "$W" branch --show-current)"   # SHA equals:
git -C "$W" rev-parse HEAD                                       # HEAD is on origin
lsof +D "$W" 2>/dev/null | awk 'NR>1 {print $1, $2}' | sort -u # prints nothing: no process inside
find "$W/target" -newermt '-2 hours' -print -quit                # prints nothing: unused for 2 hours
```

A clone that fetches only `goat2` cannot see lane branches, so ask `git ls-remote`, not `git rev-list --remotes`.
The `lsof` line prints only the short command name and pid, never a command line. Anything that fails a check (unpushed
HEAD, the review worktree's `target/` over budget, the merge checkout) is listed for the owner, never removed.

## 3. Remove

```sh
kache clean --dry-run "$W"   # the parent of target/, never target/ itself
kache clean --yes "$W"
```

A finished lane's whole worktree goes with `scripts/sweep-lane.sh <worktree>` (dry run) and then `--yes`.
Report what was freed (`df -h` before and after; `du` double-counts kache's copy-on-write clones on macOS). On a cc VM,
if kache config changed while cleaning, run `kache daemon start` and check `kache daemon status`.
