#!/usr/bin/env bash
# Builds GOAT 2 (Dev) and installs it to /Applications on this Mac.
#   goat2-host (cargo --release, kache via ~/.cargo/config.toml) + apps/web (vite) + apps/desktop (rolldown)
#   -> Electron.app renamed to "GOAT 2 (Dev).app", bundle id si.goat.goat2.dev, ad-hoc signed.
# Identity (docs/structure/10_processes.md): data ~/.goat2-dev, host port 3873, nothing shared with GOAT v1.
# --channel nightly builds "GOAT 2 (Nightly)" instead (owner 2026-12-03): bundle id si.goat.goat2.nightly, data
# ~/.goat2 (Release Pen channel, the existing ~/.goat2/pen node), host port 3874, renderer scheme goat2-nightly,
# its own computer use helper (si.goat.goat2.nightly.computer-use), Developer ID signing required.
# --channel stable builds "GOAT 2": bundle id si.goat.goat2, data ~/.goat2-release (Release Pen channel), host
# port 3875, renderer scheme goat2, its own computer use helper (si.goat.goat2.computer-use), Developer ID
# signing required. The channel is stamped into build-info.json, so the app needs no environment variable
# (apps/desktop/src/app/desktopChannel.ts).
#
# Usage: scripts/build-dev-app.sh [--channel dev|nightly|stable] [--version <semver>] [--no-install] [--no-open] [--allow-self-replace] [--with-tests | --skip-tests] [--sign-identity <id> | --ad-hoc]
#   --channel     dev (default), nightly, or stable; all three apps install and run side by side
#   --version     override CFBundleShortVersionString and package.json version (default 0.0.$BUILD_NUMBER)
#   (default)     build origin/goat2 and install it here
#   --no-install  build the checkout this script lives in, into build/goat2-<channel>/ (lane testing)
#   --no-open     do not relaunch the app after installing (it is relaunched only if it was running)
#   --allow-self-replace  override the self-hosting guard when replacing the app that encloses this shell
#   --with-tests  also run the full test gate before building: pnpm -r typecheck, cargo test --workspace --locked
#                 and the macOS real-FSEvents test (opt-in since owner 2026-12-01, 3-tier smart verification)
#   --skip-tests  the default; accepted so callers can say it explicitly
#   --sign-identity <id>  sign app, goat2-host, and helper with this codesigning identity (name or SHA-1), or
#                 "auto" (the default). Dev auto takes this Mac's own Developer ID Application identity, else
#                 its Apple Development identity, of any team (scripts/lib/mac-sign-identity.sh), so the app
#                 and its computer use helper share one team and macOS keeps one privacy entry for the helper
#                 (docs/operations/computer-use-dev.md); with none, or when this session cannot sign, Dev
#                 builds ad-hoc. Nightly and Stable take only the release team's Developer ID and never fall
#                 back. Also via GOAT2_MAC_SIGN_IDENTITY (and GOAT2_CUA_SIGN_IDENTITY for Dev).
#   --ad-hoc      force ad-hoc signing (equivalent to --sign-identity -)
#   --build-sha <sha> --out-tag <tag>  internal, the remote half: build <sha> in ~/.cache/goat2/devbuild
#                 and hand the app over in ~/.cache/goat2/devbuild_out/<tag>/
#
# Developer ID signing (Nightly, Stable, or an explicit --sign-identity) needs the build Mac's login keychain,
# which SSH sessions cannot use (codesign then fails with errSecInternalComponent minutes into the build). The
# machine that signs runs scripts/release/mac-runner-preflight.sh --signing right after the checkout, before
# any build step: keychain unlocked, the identity present, one real codesign, gh on PATH. On failure it stops
# within seconds; run the build from the build Mac's logged-in GUI session instead (a GOAT 2 thread on that
# Mac, whose host is a GUI LaunchAgent) or log in at its console. Dev with auto or --ad-hoc skips the check.
#
# Installing (owner 2026-11-28, docs/lanes/PART1.md):
# - reads the pushed goat2 head with git ls-remote (owner 2026-11-29: only gated merges are pushed, so
#   no merge lock; waiting for it starved the build while lanes merged back to back);
# - builds that SHA in a detached worktree ~/.cache/goat2/devbuild (cleaned, node_modules and target
#   kept), never in ~/Developer/goat2, at nice 10, on GOAT2_DEVBUILD_HOST (default mac-studio, so this Mac
#   keeps its CPU; GOAT2_DEVBUILD_HOST=local builds here). ~/Developer holds only the merge checkout
#   (owner 2026-12-01); a build worktree left at the old ~/Developer/goat2_devbuild is moved over once;
# - a remote build is copied back with rsync, quarantine is stripped (xattr -cr), the signature and the
#   stamp (that SHA, clean) are verified, then it is installed;
# - a fast build by default (owner 2026-12-01, docs/lanes/PART1.md "3-tier smart verification"): disk-preflight,
#   pnpm build, cargo build --release --locked, signing, verify-electron-fuses, the bundle checks below and
#   .dSYM cleanup. The test suites are skipped: goat2 is gated by lane-merge.sh and the coordinator's periodic
#   full cargo test --workspace batches. --with-tests restores the full test gate, which refuses to build when
#   pnpm -r typecheck or cargo test --workspace --locked fails. --locked refuses an out-of-date Cargo.lock.
set -euo pipefail

CHANNEL="dev"
VERSION_ARG=""
INSTALL_DIR="/Applications"
INSTALL=1
OPEN=1
ALLOW_SELF_REPLACE=0
RUN_TESTS=0
BUILD_SHA=""
OUT_TAG_ARG=""
SIGN_IDENTITY_ARG="${GOAT2_MAC_SIGN_IDENTITY:-}"
RELEASE_KEY_FILE="${GOAT2_RELEASE_PUBLIC_KEY_FILE:-}"
if [[ -n "$RELEASE_KEY_FILE" && -f "$RELEASE_KEY_FILE" ]]; then
  RELEASE_KEY_FILE="$(realpath "$RELEASE_KEY_FILE")"
fi
while [[ $# -gt 0 ]]; do
  case "$1" in
    --channel)
      CHANNEL="${2:-}"
      [[ "$CHANNEL" == "dev" || "$CHANNEL" == "nightly" || "$CHANNEL" == "stable" ]] || { echo "--channel needs dev, nightly, or stable" >&2; exit 2; }
      shift
      ;;
    --version)
      VERSION_ARG="${2:-}"
      VERSION_RE='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?$'
      [[ "$VERSION_ARG" =~ $VERSION_RE ]] || { echo "--version needs a valid semver (e.g. 2.0.0 or 2.0.0-nightly.20261203.1)" >&2; exit 2; }
      shift
      ;;
    --no-install) INSTALL=0 ;;
    --no-open) OPEN=0 ;;
    --allow-self-replace) ALLOW_SELF_REPLACE=1 ;;
    --with-tests) RUN_TESTS=1 ;;
    --skip-tests) RUN_TESTS=0 ;;
    --ad-hoc) SIGN_IDENTITY_ARG="-" ;;
    --sign-identity)
      SIGN_IDENTITY_ARG="${2:-}"
      [[ -n "$SIGN_IDENTITY_ARG" ]] || { echo "--sign-identity needs an identity name, SHA-1, 'auto', or '-'" >&2; exit 2; }
      shift
      ;;
    --build-sha)
      BUILD_SHA="${2:-}"
      [[ "$BUILD_SHA" =~ ^[0-9a-f]{40}$ ]] || { echo "--build-sha needs a full commit SHA" >&2; exit 2; }
      INSTALL=0
      shift
      ;;
    --out-tag)
      OUT_TAG_ARG="${2:-}"
      [[ "$OUT_TAG_ARG" =~ ^[A-Za-z0-9._-]+$ ]] || { echo "--out-tag needs a plain name" >&2; exit 2; }
      shift
      ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done
# The computer use helper's own override names the Dev signing identity too, so one variable signs both.
if [[ -z "$SIGN_IDENTITY_ARG" && "$CHANNEL" == "dev" ]]; then
  SIGN_IDENTITY_ARG="${GOAT2_CUA_SIGN_IDENTITY:-}"
fi

# Channel identity: keep in step with apps/desktop/src/app/desktopChannel.ts and scripts/build-computer-use-helper.sh.
# Nightly has its own icon colour (assets/goat2/README.md); Dev and Stable share one icon.
ICON_DIR="assets/goat2"
case "$CHANNEL" in
  dev)
    APP_NAME="GOAT 2 (Dev)"
    BUNDLE_ID="si.goat.goat2.dev"
    APP_SCHEME="goat2-dev"
    CU_HELPER_ID="si.goat.goat2.dev.computer-use"
    ;;
  nightly)
    APP_NAME="GOAT 2 (Nightly)"
    BUNDLE_ID="si.goat.goat2.nightly"
    APP_SCHEME="goat2-nightly"
    CU_HELPER_ID="si.goat.goat2.nightly.computer-use"
    ICON_DIR="assets/goat2/nightly"
    # goat2-host pins nightly bundles to the GOAT Developer ID team (cua/permissions.rs) and the nightly
    # computer use helper refuses ad-hoc signing (build-computer-use-helper.sh).
    if [[ "$SIGN_IDENTITY_ARG" == "-" ]]; then
      echo "GOAT 2 (Nightly) needs a Developer ID signature; --ad-hoc is Dev only" >&2
      exit 2
    fi
    ;;
  stable)
    APP_NAME="GOAT 2"
    BUNDLE_ID="si.goat.goat2"
    APP_SCHEME="goat2"
    CU_HELPER_ID="si.goat.goat2.computer-use"
    # Release builds require the GOAT Developer ID team and refuse ad-hoc signing.
    if [[ "$SIGN_IDENTITY_ARG" == "-" ]]; then
      echo "GOAT 2 needs a Developer ID signature; --ad-hoc is Dev only" >&2
      exit 2
    fi
    ;;
esac

if [[ -n "$SIGN_IDENTITY_ARG" && "$SIGN_IDENTITY_ARG" != "-" && "$SIGN_IDENTITY_ARG" != "auto" ]]; then
  # Reject newlines, quotes, and shell metacharacters (prevents injection across local/SSH signing).
  [[ "$SIGN_IDENTITY_ARG" =~ ^[A-Za-z0-9.,:_\(\)/+[:space:]@-]+$ ]] \
    || { echo "invalid --sign-identity / GOAT2_MAC_SIGN_IDENTITY value: contains unsupported characters" >&2; exit 2; }
fi

[[ "$(uname -s)" == "Darwin" ]] || { echo "$APP_NAME packaging is macOS only" >&2; exit 1; }
# fetch-cua-driver.sh needs gh, and a non-login shell (a GOAT thread, launchd) may lack Homebrew's folder.
if ! command -v gh >/dev/null 2>&1 && [[ -x /opt/homebrew/bin/gh ]]; then
  PATH="/opt/homebrew/bin:$PATH"
fi
# Developer ID signing is needed for Nightly and Stable (ad-hoc already refused above) and for an explicit
# identity on Dev; Dev with no identity or "auto" falls back to ad-hoc, and --ad-hoc never signs with a key.
NEEDS_DEVELOPER_ID=0
if [[ "$CHANNEL" != "dev" ]] || [[ -n "$SIGN_IDENTITY_ARG" && "$SIGN_IDENTITY_ARG" != "-" && "$SIGN_IDENTITY_ARG" != "auto" ]]; then
  NEEDS_DEVELOPER_ID=1
fi
# GOAT2_DEV_INSPECT=1 builds an app that still accepts a Node inspector (--inspect, SIGUSR1); by default
# the Electron fuse is off, so no other process can attach to the installed Dev app (owner 2026-11-30).
GOAT2_DEV_INSPECT="${GOAT2_DEV_INSPECT:-}"
[[ -z "$GOAT2_DEV_INSPECT" || "$GOAT2_DEV_INSPECT" == "1" ]] || { echo "GOAT2_DEV_INSPECT must be unset or 1" >&2; exit 2; }
if [[ "$GOAT2_DEV_INSPECT" == "1" && "$CHANNEL" != "dev" ]]; then
  echo "GOAT2_DEV_INSPECT=1 is for Dev builds only: $APP_NAME ($CHANNEL) never accepts a Node inspector" >&2
  exit 2
fi
case "${GOAT2_ELECTRON_RUN_AS_NODE:-}" in
  "" | 0) ;;
  *) echo "GOAT2_ELECTRON_RUN_AS_NODE must be unset or 0 for shipped apps" >&2; exit 2 ;;
esac
# One Dev build at a time per machine: the build worktree and its output are shared (review devbuild-2).
BUILD_LOCK="/tmp/goat2-devbuild.lock"
# Fixed: install and remote builds always use this folder (review devbuild4-1). There is no override;
# GOAT2_DEVBUILD_CHECK_ONLY=<path> only runs the folder check on <path> and exits (refusal tests).
DEVBUILD="$HOME/.cache/goat2/devbuild"
LEGACY_DEVBUILD="$HOME/Developer/goat2_devbuild"   # before 2026-12-01; see migrate_legacy_devbuild
DEVBUILD_MARKER="goat2-devbuild-worktree"   # file in the build worktree's own git dir
# The merge checkout on every machine (docs/lanes/PART1.md); the build worktree hangs off it.
SOURCE_REPO="$HOME/Developer/goat2"
BUILD_HOST="${GOAT2_DEVBUILD_HOST:-mac-studio}"
OUT_ROOT=".cache/goat2/devbuild_out"   # per-build hand-over folders, relative to the build host's home
OUT_TAG="$OUT_TAG_ARG"
# docs/lanes/PART1.md (goat2 1f8912e): a lock is a directory with an owner file; only its owner
# releases it, and a failed mkdir means someone else holds it.
LOCK_OWNER="goat2_desktop build-dev-app $(hostname -s) $$"
OWN_BUILD_LOCK=0
STAGE=""            # local copy of a remote build
REMOTE_LEFTOVERS=0  # 1 while a remote script copy / hand-over folder may exist on $BUILD_HOST
# take_lock <dir> <flag variable>: the flag is set right after our mkdir, so cleanup knows the
# directory is ours even if we stop before the owner line is written.
take_lock() {
  mkdir "$1" 2>/dev/null || return 1
  printf -v "$2" 1
  if ! echo "$LOCK_OWNER" > "$1/owner"; then
    rmdir "$1" 2>/dev/null || true
    printf -v "$2" 0
    echo "could not write the owner of $1: not building" >&2
    exit 1
  fi
}
# Only for a lock our own mkdir created (flag set). Our owner line: remove it. No owner line yet: we
# stopped between mkdir and the write, so the directory is still empty and rmdir removes only that;
# a directory with anyone else's owner file is never touched (review devbuild2-3).
drop_lock() {
  local owner
  owner="$(cat "$1/owner" 2>/dev/null || true)"
  if [[ "$owner" == "$LOCK_OWNER" ]]; then
    rm -rf "$1"
  elif [[ -z "$owner" ]]; then
    rmdir "$1" 2>/dev/null || true
  fi
}
cleanup() {
  if [[ $OWN_BUILD_LOCK == 1 ]]; then drop_lock "$BUILD_LOCK"; OWN_BUILD_LOCK=0; fi
  if [[ -n "$STAGE" && -d "$STAGE" ]]; then rm -rf "$STAGE"; fi
  if [[ $REMOTE_LEFTOVERS == 1 ]]; then
    ssh -o BatchMode=yes "$BUILD_HOST" "rm -rf \$HOME/$OUT_ROOT/$OUT_TAG; rm -f \$HOME/$REMOTE_SCRIPT" || true
  fi
}
# Installed before any mkdir so no exit path after taking a lock can leave it behind (SIGKILL aside).
trap cleanup EXIT

# The Developer ID team goat2-host pins for Nightly and Stable bundles (GOAT_DEVELOPER_ID_TEAM in the
# checkout $1's crates/goat2-host-cua/src/cua/permissions/signature.rs), so no script carries its own copy.
read_release_team() {
  local team
  team="$(sed -n 's/^pub const GOAT_DEVELOPER_ID_TEAM: &str = "\([A-Z0-9]\{10\}\)";$/\1/p' \
    "$1/crates/goat2-host-cua/src/cua/permissions/signature.rs" 2>/dev/null | head -n 1)"
  [[ -n "$team" ]] || { echo "cannot read the release team (GOAT_DEVELOPER_ID_TEAM) from $1: not building $APP_NAME" >&2; return 1; }
  printf '%s\n' "$team"
}

# Runs on the machine that signs, in the checkout it builds ($1), before any build step: proves within
# seconds that this session can sign with Developer ID (scripts/release/mac-runner-preflight.sh --signing).
signing_preflight() {
  local preflight="$1/scripts/release/mac-runner-preflight.sh" args out
  [[ $NEEDS_DEVELOPER_ID == 1 ]] || return 0
  if [[ ! -f "$preflight" ]] || ! grep -q -- '--signing)' "$preflight"; then
    echo "==> checks: $COMMIT predates the signing preflight: the keychain is NOT checked before the build"
    return 0
  fi
  args=(--signing)
  if [[ -n "$SIGN_IDENTITY_ARG" && "$SIGN_IDENTITY_ARG" != "auto" ]]; then
    args+=(--identity "$SIGN_IDENTITY_ARG")
    [[ "$CHANNEL" == "dev" ]] && args+=(--any-team)
  fi
  echo "==> checks: Developer ID signing preflight on $(hostname -s)"
  if ! out="$(bash "$preflight" "${args[@]}" 2>&1)"; then
    printf '%s\n' "$out" | grep -v '^  ok ' >&2
    echo "$APP_NAME needs Developer ID signing, and this session on $(hostname -s) cannot sign (see FAIL above): not building." >&2
    echo "SSH sessions cannot use the login keychain. Run the build from the logged-in GUI session on $(hostname -s) (e.g. a GOAT 2 thread on that Mac, whose host is a GUI LaunchAgent), or log in at its console; Dev builds can use --channel dev or --ad-hoc." >&2
    exit 1
  fi
  printf '%s\n' "$out" | grep -E '^  (ok    (signing identity|codesign can)|info)' || true
}

# Dev "auto" (the default), on the machine that signs, in the checkout it builds ($1): sign with this Mac's
# own certificate when it has one (scripts/lib/mac-sign-identity.sh: Developer ID Application, else Apple
# Development, any team), proven usable here by one real codesign. GOAT 2 (Dev) and its computer use helper
# then share that team, which goat2-host requires of a team-signed Dev helper, and the helper's designated
# requirement keeps one macOS privacy entry across rebuilds. No certificate, or one this session cannot use
# (SSH has no login keychain): ad-hoc, with a note. Sets SIGN_IDENTITY_ARG to the SHA-1 or "-".
resolve_dev_identity() {
  local lib="$1/scripts/lib/mac-sign-identity.sh" preflight="$1/scripts/release/mac-runner-preflight.sh" out
  [[ "$CHANNEL" == "dev" ]] || return 0
  [[ -z "$SIGN_IDENTITY_ARG" || "$SIGN_IDENTITY_ARG" == "auto" ]] || return 0
  if [[ ! -f "$lib" ]]; then
    echo "==> signing: $COMMIT predates scripts/lib/mac-sign-identity.sh: Dev builds ad-hoc"
    SIGN_IDENTITY_ARG="-"
    return 0
  fi
  # shellcheck source-path=SCRIPTDIR source=lib/mac-sign-identity.sh
  source "$lib"
  if ! goat_mac_sign_pick_dev "$(security find-identity -v -p codesigning 2>/dev/null || true)"; then
    goat_mac_adhoc_note "GOAT 2 Computer Use (Dev)"
    SIGN_IDENTITY_ARG="-"
    return 0
  fi
  if [[ "$GOAT_SIGN_CHOICES" -gt 1 ]]; then
    echo "note: $GOAT_SIGN_CHOICES $GOAT_SIGN_KIND identities in the keychain; using '$GOAT_SIGN_NAME' (first by name). Pin another with GOAT2_CUA_SIGN_IDENTITY=<name or SHA-1>." >&2
  fi
  echo "==> checks: Dev signing preflight for '$GOAT_SIGN_NAME' on $(hostname -s)"
  if out="$(bash "$preflight" --signing --identity "$GOAT_SIGN_SHA1" --any-team 2>&1)"; then
    SIGN_IDENTITY_ARG="$GOAT_SIGN_SHA1"
    echo "==> signing: $GOAT_SIGN_NAME (auto)"
  else
    printf '%s\n' "$out" | grep -v '^  ok ' >&2
    echo "WARNING: this session on $(hostname -s) cannot sign with '$GOAT_SIGN_NAME' (see FAIL above): $APP_NAME builds ad-hoc." >&2
    goat_mac_adhoc_note "GOAT 2 Computer Use (Dev)"
    SIGN_IDENTITY_ARG="-"
  fi
}

# On-disk form of a path that may not exist yet: realpath of the existing parent + the last name.
# On a case-insensitive disk git can record ~/Developer while the folder is ~/developer, and bash's
# pwd -P keeps the case it was given (seen on mac-studio), so every comparison uses this form.
ondisk_path() {
  if [[ -e "$1" ]]; then
    realpath "$1"
  else
    local parent
    parent="$(dirname "$1")"
    [[ -d "$parent" ]] || { echo "$parent does not exist" >&2; return 1; }
    echo "$(realpath "$parent")/$(basename "$1")"
  fi
}

# $DEVBUILD must be the dedicated worktree: never the merge checkout, the checkout this script runs
# from, the repository's main worktree, any other worktree, or a folder inside one of them, whether or
# not it exists yet (reviews devbuild-1, devbuild2-1). An existing one must be a registered worktree root.
check_devbuild_path() {
  local repo="$1" real path p
  real="$(ondisk_path "$DEVBUILD")" || { echo "bad build folder $DEVBUILD: not building" >&2; exit 1; }
  local protected=("$SOURCE_REPO" "$repo" "${INVOKED_REPO:-}")
  while IFS= read -r path; do protected+=("$path"); done \
    < <(git -C "$repo" worktree list --porcelain | sed -n 's/^worktree //p')
  local registered=0
  for path in "${protected[@]}"; do
    [[ -n "$path" && -d "$path" ]] || continue
    p="$(realpath "$path")"
    if [[ "$real" == "$p" ]]; then
      # Only the dedicated worktree itself may match a registered path, and never a protected checkout.
      if [[ "$p" == "$(realpath "$SOURCE_REPO" 2>/dev/null)" || "$p" == "$(realpath "$repo")" ||
        ( -n "${INVOKED_REPO:-}" && "$p" == "$(realpath "${INVOKED_REPO}")" ) ||
        "$p" == "$(realpath "$(git -C "$repo" worktree list --porcelain | sed -n '1s/^worktree //p')")" ]]; then
        echo "$DEVBUILD is $path, not the dedicated build worktree: not building" >&2
        exit 1
      fi
      registered=1
    elif [[ "$real" == "$p"/* ]]; then
      echo "$DEVBUILD is inside $path: not building" >&2
      exit 1
    fi
  done
  if [[ -e "$DEVBUILD" ]]; then
    local top
    top="$(git -C "$DEVBUILD" rev-parse --show-toplevel 2>/dev/null || true)"
    [[ -n "$top" ]] && top="$(realpath "$top")"
    if [[ "$top" != "$real" || $registered != 1 ]]; then
      echo "$DEVBUILD exists but is not a registered worktree root of $repo: not building" >&2
      exit 1
    fi
    # Identity (review devbuild3-1): only a worktree this script made carries the marker in its own git
    # dir. Any other registered worktree (another lane's, whatever its path) is refused before
    # checkout --force / clean -fdx can touch it. A build worktree made before markers existed is adopted
    # only by migrate_legacy_devbuild, from the old default path and only with a detached HEAD.
    local marker
    marker="$(git -C "$DEVBUILD" rev-parse --absolute-git-dir)/$DEVBUILD_MARKER"
    if [[ ! -f "$marker" ]]; then
      echo "$DEVBUILD is a worktree this script did not create (no $DEVBUILD_MARKER marker): not building" >&2
      exit 1
    fi
  fi
}

# Owner 2026-12-01: the build worktree moved from ~/Developer/goat2_devbuild to ~/.cache/goat2/devbuild.
# When the new folder does not exist yet, a build worktree at the old path is moved over once so its warm
# target/ and node_modules come along: only a registered worktree root of $1 that carries the marker or,
# made before markers existed, has a detached HEAD (lane worktrees are on goat2_<lane> branches). Anything
# else at the old path is left alone, and a failed move only warns: the build then starts a fresh worktree.
migrate_legacy_devbuild() {
  local repo="$1" legacy path found="" gitdir
  [[ ! -e "$DEVBUILD" && -d "$LEGACY_DEVBUILD" ]] || return 0
  legacy="$(realpath "$LEGACY_DEVBUILD")"
  while IFS= read -r path; do
    [[ -n "$path" && -d "$path" && "$(realpath "$path")" == "$legacy" ]] && found="$path"
  done < <(git -C "$repo" worktree list --porcelain | sed -n 's/^worktree //p')
  [[ -n "$found" && "$(realpath "$(git -C "$LEGACY_DEVBUILD" rev-parse --show-toplevel 2>/dev/null)" 2>/dev/null)" == "$legacy" ]] \
    || return 0
  gitdir="$(git -C "$LEGACY_DEVBUILD" rev-parse --absolute-git-dir)"
  if [[ ! -f "$gitdir/$DEVBUILD_MARKER" ]] && git -C "$LEGACY_DEVBUILD" symbolic-ref -q HEAD >/dev/null; then
    return 0
  fi
  echo "==> moving the build worktree $LEGACY_DEVBUILD to $DEVBUILD"
  if git -C "$repo" worktree move "$found" "$DEVBUILD"; then
    gitdir="$(git -C "$DEVBUILD" rev-parse --absolute-git-dir)"
    [[ -f "$gitdir/$DEVBUILD_MARKER" ]] || echo "goat2 Dev build worktree (scripts/build-dev-app.sh)" > "$gitdir/$DEVBUILD_MARKER"
  else
    echo "warning: could not move $LEGACY_DEVBUILD; building in a fresh $DEVBUILD (remove the old one with git worktree remove)" >&2
  fi
}

# Checks <sha> out detached in $DEVBUILD (a worktree of $1), cleaned except dependency/Rust caches.
# Never updates origin/goat2 here (lanes merging in that repo rely on it under their merge lock): a
# missing commit is fetched by SHA, which only writes FETCH_HEAD (review devbuild2-2).
prepare_devbuild() {
  local repo="$1" sha="$2"
  git -C "$repo" cat-file -e "$sha^{commit}" 2>/dev/null || git -C "$repo" fetch -q origin "$sha"
  git -C "$repo" cat-file -e "$sha^{commit}"
  mkdir -p "$(dirname "$DEVBUILD")"
  migrate_legacy_devbuild "$repo"
  check_devbuild_path "$repo"
  if [[ -e "$DEVBUILD" ]]; then
    git -C "$DEVBUILD" checkout -q --detach --force "$sha"
  else
    echo "==> creating the build worktree $DEVBUILD"
    git -C "$repo" worktree add -q --detach "$DEVBUILD" "$sha"
    echo "goat2 Dev build worktree (scripts/build-dev-app.sh)" > "$(git -C "$DEVBUILD" rev-parse --absolute-git-dir)/$DEVBUILD_MARKER"
    check_devbuild_path "$repo"
  fi
  git -C "$DEVBUILD" clean -q -fdx -e node_modules -e target
  if [[ "$(git -C "$DEVBUILD" rev-parse HEAD)" != "$sha" || -n "$(git -C "$DEVBUILD" status --porcelain)" ]]; then
    echo "$DEVBUILD is not a clean checkout of $sha: not building" >&2
    git -C "$DEVBUILD" status --short >&2
    exit 1
  fi
}


# Installs the .app at $1 (stamp already checked) to /Applications, quitting and relaunching a running one.
# The embedded computer use helper (lane P3-U, G36) must be the build the app was stamped with: its
# bundle id, the code directory hash and driver version stamped into the app's Info.plist before
# signing (GOAT2ComputerUseHelperCDHash, GOAT2CuaDriverVersion), a strict deep signature, and that
# driver. Checked on the build host after signing and again on the installing Mac after the copy.
cu_helper_check() {
  local app="$1" helper id cdhash want_cdhash want_driver driver
  helper="$(find "$app/Contents/Helpers" -maxdepth 1 -name '*.app' -print -quit 2>/dev/null)"
  want_cdhash="$(/usr/libexec/PlistBuddy -c 'Print :GOAT2ComputerUseHelperCDHash' "$app/Contents/Info.plist" 2>/dev/null || true)"
  want_driver="$(/usr/libexec/PlistBuddy -c 'Print :GOAT2CuaDriverVersion' "$app/Contents/Info.plist" 2>/dev/null || true)"
  [[ -n "$helper" && -n "$want_cdhash" && -n "$want_driver" ]] || {
    echo "the app carries no computer use helper or no helper stamp: not installing" >&2; return 1; }
  id="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$helper/Contents/Info.plist" 2>/dev/null || true)"
  cdhash="$(codesign -dvvv "$helper" 2>&1 | sed -n 's/^CDHash=//p')"
  driver="$(env -i "$helper/Contents/Resources/cua-driver/cua-driver" --version 2>&1 || true)"
  # shellcheck disable=SC2015 # the message must run when either the match or the verify fails
  [[ "$id" == "$CU_HELPER_ID" && "$cdhash" == "$want_cdhash" \
    && "$driver" == "cua-driver $want_driver" ]] && codesign --verify --strict --deep "$helper" \
    || { echo "the embedded computer use helper is '$id' cdhash '$cdhash' driver '$driver' (expected $CU_HELPER_ID, $want_cdhash, cua-driver $want_driver) or does not verify: not installing" >&2; return 1; }
}

# Self-hosting safety: scrub ambient GOAT 2 host/agent runtime vars inside test subshells so
# --with-tests never inherits a running GOAT 2 app's data dir, port, owner id, or bundled helpers.
scrub_test_env() {
  local name
  while IFS= read -r name; do
    case "$name" in
      GOAT2_*|GOAT_*|T3CODE_*|T3_ACP_MCP_*|ELECTRON_RUN_AS_NODE) unset "$name" ;;
    esac
  done < <(compgen -e)
}

# Self-hosting safety: refuse to quit/delete/replace the app bundle that is currently running this
# script (via macOS TCC responsible process or ancestor executable path). Replacing the enclosing
# app kills this shell mid-install and can leave /Applications/<APP_NAME>.app deleted or partial.
# Installing another channel side-by-side (e.g. Dev while running inside Nightly) is allowed.
check_not_replacing_self() {
  [[ $ALLOW_SELF_REPLACE == 1 ]] && return 0
  local target="$INSTALL_DIR/$APP_NAME.app"
  local detected=""
  if [[ -n "${GOAT2_SELF_INSTALL_CHECK_ONLY:-}" && ( -n "${GOAT2_SELF_INSTALL_MOCK_BUNDLE_ID:-}" || -n "${GOAT2_SELF_INSTALL_MOCK_APP:-}" ) ]]; then
    if [[ "${GOAT2_SELF_INSTALL_MOCK_BUNDLE_ID:-}" == "$BUNDLE_ID" || "${GOAT2_SELF_INSTALL_MOCK_APP:-}" == "$target" ]]; then
      detected="${GOAT2_SELF_INSTALL_MOCK_BUNDLE_ID:-${GOAT2_SELF_INSTALL_MOCK_APP:-}}"
    fi
  else
    detected="$(python3 - "$BUNDLE_ID" "$target" <<'PY' 2>/dev/null || true
import ctypes, os, pathlib, plistlib, subprocess, sys

want_bundle, want_app = sys.argv[1], os.path.realpath(sys.argv[2])
lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
lib.responsibility_get_pid_responsible_for_pid.argtypes = [ctypes.c_int]
lib.responsibility_get_pid_responsible_for_pid.restype = ctypes.c_int
lib.proc_pidpath.argtypes = [ctypes.c_int, ctypes.c_void_p, ctypes.c_uint32]
lib.proc_pidpath.restype = ctypes.c_int

def pid_exe(pid: int) -> str:
    if pid <= 1:
        return ""
    buf = ctypes.create_string_buffer(4096)
    n = lib.proc_pidpath(pid, buf, len(buf))
    return buf.value.decode("utf-8", "replace") if n > 0 else ""

def enclosing_app(exe: str):
    if not exe:
        return "", ""
    p = pathlib.Path(exe)
    for parent in [p, *p.parents]:
        if parent.suffix == ".app":
            plist = parent / "Contents" / "Info.plist"
            bid = ""
            if plist.is_file():
                try:
                    with plist.open("rb") as f:
                        bid = str(plistlib.load(f).get("CFBundleIdentifier", ""))
                except Exception:
                    pass
            return os.path.realpath(str(parent)), bid
    return "", ""

pids = []
rpid = lib.responsibility_get_pid_responsible_for_pid(os.getpid())
if rpid > 1:
    pids.append(rpid)
cur = os.getpid()
for _ in range(32):
    if cur <= 1:
        break
    pids.append(cur)
    out = subprocess.run(["ps", "-o", "ppid=", "-p", str(cur)], capture_output=True, text=True)
    try:
        nxt = int(out.stdout.strip())
    except ValueError:
        break
    if nxt <= 1 or nxt == cur:
        break
    cur = nxt

seen = set()
for pid in pids:
    if pid in seen:
        continue
    seen.add(pid)
    app_path, bid = enclosing_app(pid_exe(pid))
    if bid == want_bundle or (app_path and app_path == want_app):
        print(bid or app_path)
        sys.exit(0)
PY
)"
  fi
  if [[ -n "$detected" ]]; then
    echo "REFUSED: scripts/build-dev-app.sh is running inside $APP_NAME ($detected); quitting and replacing it would terminate this session mid-install. Run with --no-install, install from outside $APP_NAME, or pass --allow-self-replace only from a detached process." >&2
    exit 1
  fi
}

install_app() {
  local src="$1" stamp="$2"
  local target="$INSTALL_DIR/$APP_NAME.app"
  check_not_replacing_self
  # pgrep -f takes a regex; escape the parentheses and dots in the app path.
  local target_re
  # shellcheck disable=SC2016 # the sed expression is literal: it escapes regex characters, $ among them
  target_re="$(printf '%s' "$target/Contents/MacOS/" | sed 's/[][\.*^$()+?{}|]/\\&/g')"
  local was_running=0
  if pgrep -f "$target_re" >/dev/null; then
    was_running=1
    echo "==> quitting the running $APP_NAME (quitting ends its work)"
    osascript -e "tell application id \"$BUNDLE_ID\" to quit" || true
    for _ in $(seq 1 100); do pgrep -f "$target_re" >/dev/null || break; sleep 0.2; done
    if pgrep -f "$target_re" >/dev/null; then
      echo "$APP_NAME did not quit within 20 s; quit it and run again" >&2
      exit 1
    fi
  fi
  if [[ -e "$target" ]]; then
    local existing
    existing="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$target/Contents/Info.plist" 2>/dev/null || true)"
    if [[ "$existing" != "$BUNDLE_ID" ]]; then
      echo "$target exists with bundle id '$existing'; not replacing it" >&2
      exit 1
    fi
    rm -rf "$target"
  fi
  ditto "$src" "$target"
  echo "installed: $target ($stamp)"
  if [[ $was_running == 1 && $OPEN == 1 ]]; then
    # open hands the caller's environment to the app. Started from a GOAT thread that would leak its
    # variables (ELECTRON_RUN_AS_NODE, CODEX_HOME, GOAT v1 MCP credentials, ...) into the host and every
    # agent; relaunch with the minimal environment the app gets from Finder instead.
    env -i HOME="$HOME" USER="${USER:-$(id -un)}" LOGNAME="${LOGNAME:-$(id -un)}" SHELL="${SHELL:-/bin/zsh}" \
      TMPDIR="${TMPDIR:-/tmp/}" PATH="/usr/bin:/bin:/usr/sbin:/sbin" open "$target"
    echo "relaunched $APP_NAME"
  fi
}

# After a successful install, prune the build worktree's target/ to its last build (owner 2026-11-30: it
# had grown to 78 GB on mac-studio). The bulk is target/debug, the test gate's per-commit test binaries
# and debug units; they go. target/release (the app's goat2-host and helpers) stays, so the next build
# still starts warm, and kache restores cleared units from its cache. Best effort: the app is already
# installed, so a failed prune only warns. It never runs while another Dev build holds the build lock.
PRUNE_BODY="$(cat <<'PRUNE_EOF'
cd "$HOME/.cache/goat2/devbuild" 2>/dev/null || exit 0
before="$(du -sk target 2>/dev/null | cut -f1)"
cargo clean -q --profile dev || exit 1
after="$(du -sk target 2>/dev/null | cut -f1)"
echo "pruned ~/.cache/goat2/devbuild/target on $(hostname -s): $(( ${before:-0} / 1048576 )) GB -> $(( ${after:-0} / 1048576 )) GB (target/debug cleared, release kept)"
PRUNE_EOF
)"
prune_devbuild_local() {
  # Called with this run's build lock still held.
  bash -c "$PRUNE_BODY" || echo "warning: could not prune $DEVBUILD/target (the install itself succeeded)" >&2
}
prune_devbuild_remote() {
  # The build host released its lock when it handed the app over; take it again so a build that
  # started meanwhile is never pruned under its feet. The script goes over stdin (no quoting layers).
  {
    printf 'LOCK=%q\n' "$BUILD_LOCK"
    cat <<'LOCK_EOF'
mkdir "$LOCK" 2>/dev/null || { echo "skipping the prune: another Dev build holds $LOCK on $(hostname -s)"; exit 0; }
echo "goat2_desktop prune $(hostname -s) $$" > "$LOCK/owner"
trap 'rm -rf "$LOCK"' EXIT
LOCK_EOF
    printf '%s\n' "$PRUNE_BODY"
  } | ssh -o BatchMode=yes "$BUILD_HOST" "zsh -l -c 'bash -s'" \
    || echo "warning: could not prune ~/.cache/goat2/devbuild/target on $BUILD_HOST (the install itself succeeded)" >&2
}

if [[ -n "${GOAT2_SELF_INSTALL_CHECK_ONLY:-}" ]]; then
  # Test hook for the self-replace refusal and --with-tests env scrubber: no lock, build, or install.
  if [[ "${GOAT2_SELF_INSTALL_CHECK_ONLY}" == "env" ]]; then
    ( scrub_test_env; compgen -e | grep -E '^(GOAT2_|GOAT_|T3CODE_|T3_ACP_MCP_|ELECTRON_RUN_AS_NODE)' | sort || true )
    exit 0
  fi
  if [[ $INSTALL == 1 ]]; then
    check_not_replacing_self
  fi
  echo "self-install check ok: channel=$CHANNEL install=$INSTALL"
  exit 0
fi

if [[ -n "${GOAT2_DEVBUILD_CHECK_ONLY:-}" ]]; then
  # Test hook for the build-folder guard: no lock, fetch, checkout, clean, build or install.
  INVOKED_REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
  DEVBUILD="$GOAT2_DEVBUILD_CHECK_ONLY"
  check_devbuild_path "$INVOKED_REPO"
  echo "check only: $DEVBUILD would be accepted as the build worktree"
  exit 0
fi

if [[ $INSTALL == 1 ]]; then
  check_not_replacing_self
  INVOKED_REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
  # Held for the whole run (build, copy, install): one Dev build at a time on this Mac.
  if ! take_lock "$BUILD_LOCK" OWN_BUILD_LOCK; then
    echo "another Dev build is running ($BUILD_LOCK: $(cat "$BUILD_LOCK/owner" 2>/dev/null)): not building" >&2
    exit 1
  fi
  # The pushed head, read straight from GitHub: only a merge that passed every gate is pushed, so it is
  # always a tested SHA, and reading it touches no checkout and no merge lock (owner 2026-11-29). The
  # build fetches that exact commit by SHA (prepare_devbuild, here or on the build host).
  SHA="$(git -C "$INVOKED_REPO" ls-remote origin refs/heads/goat2 | cut -f1)"
  [[ "$SHA" =~ ^[0-9a-f]{40}$ ]] || { echo "could not read the goat2 head from origin: not building" >&2; exit 1; }
  COMMIT="${SHA:0:12}"

  if [[ "$BUILD_HOST" != "local" ]]; then
    OUT_TAG="$COMMIT-$(hostname -s)-$$-$(date +%s)"
    REMOTE_SCRIPT=".cache/goat2/.goat2-build-dev-app.$OUT_TAG.sh"
    echo "==> building goat2 $COMMIT on $BUILD_HOST"
    REMOTE_LEFTOVERS=1
    ssh -o BatchMode=yes "$BUILD_HOST" "mkdir -p .cache/goat2 && cat > $REMOTE_SCRIPT" < "${BASH_SOURCE[0]}"
    TEST_FLAG="--skip-tests"
    [[ $RUN_TESTS == 1 ]] && TEST_FLAG="--with-tests"
    # Login shell for the build host's PATH (node, pnpm, cargo, kache). Pass the remote invocation
    # over stdin without nested shell quoting layers (matching prune_devbuild_remote); the build
    # script itself still runs with `< /dev/null` so no build step reads from ssh.
    {
      printf 'GOAT2_DEV_INSPECT=%q\n' "$GOAT2_DEV_INSPECT"
      printf 'CHANNEL=%q\n' "$CHANNEL"
      printf 'VERSION_ARG=%q\n' "$VERSION_ARG"
      printf 'REMOTE_SCRIPT=%q\n' "$REMOTE_SCRIPT"
      printf 'SHA=%q\n' "$SHA"
      printf 'OUT_TAG=%q\n' "$OUT_TAG"
      printf 'TEST_FLAG=%q\n' "$TEST_FLAG"
      printf 'SIGN_IDENTITY_ARG=%q\n' "$SIGN_IDENTITY_ARG"
      cat <<'REMOTE_BUILD_EOF'
args=(--channel "$CHANNEL" --build-sha "$SHA" --out-tag "$OUT_TAG" "$TEST_FLAG")
if [[ -n "$VERSION_ARG" ]]; then
  args+=(--version "$VERSION_ARG")
fi
if [[ "$SIGN_IDENTITY_ARG" == "-" ]]; then
  args+=(--ad-hoc)
elif [[ -n "$SIGN_IDENTITY_ARG" ]]; then
  args+=(--sign-identity "$SIGN_IDENTITY_ARG")
fi
GOAT2_DEV_INSPECT="$GOAT2_DEV_INSPECT" bash "$HOME/$REMOTE_SCRIPT" "${args[@]}" < /dev/null
rc=$?
rm -f "$HOME/$REMOTE_SCRIPT"
exit $rc
REMOTE_BUILD_EOF
    } | ssh -o BatchMode=yes "$BUILD_HOST" "zsh -l -s"
    STAGE="$(mktemp -d "${TMPDIR:-/tmp}/goat2-devbuild-fetch.XXXXXX")"
    echo "==> copying the app back from $BUILD_HOST"
    rsync -a --delete "$BUILD_HOST:$OUT_ROOT/$OUT_TAG/" "$STAGE/"
    ssh -o BatchMode=yes "$BUILD_HOST" "rm -rf \$HOME/$OUT_ROOT/$OUT_TAG"
    REMOTE_LEFTOVERS=0
    FETCHED="$STAGE/$APP_NAME.app"
    # Files copied off another machine can carry quarantine; macOS would then refuse the ad-hoc app.
    xattr -cr "$FETCHED"
    codesign --verify --deep --strict "$FETCHED"
    if [[ "$CHANNEL" == "nightly" || "$CHANNEL" == "stable" ]]; then
      RELEASE_TEAM="$(read_release_team "$INVOKED_REPO")" || exit 1
      FETCHED_TEAM="$(codesign -dvvv "$FETCHED" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
      if [[ "$FETCHED_TEAM" != "$RELEASE_TEAM" ]]; then
        echo "$APP_NAME ($CHANNEL) from $BUILD_HOST has TeamIdentifier '${FETCHED_TEAM:-none}', expected $RELEASE_TEAM: not installing" >&2
        exit 1
      fi
    fi
    cu_helper_check "$FETCHED" || exit 1
    STAMP="$(/usr/libexec/PlistBuddy -c 'Print :GOAT2Commit' "$FETCHED/Contents/Info.plist")"
    STAMP_DIRTY="$(/usr/libexec/PlistBuddy -c 'Print :GOAT2Dirty' "$FETCHED/Contents/Info.plist")"
    if [[ "$STAMP" != "$SHA" || "$STAMP_DIRTY" != "false" ]]; then
      echo "the app from $BUILD_HOST is stamped '$STAMP' (dirty $STAMP_DIRTY), expected $SHA (clean): not installing" >&2
      exit 1
    fi
    install_app "$FETCHED" "goat2 $COMMIT, built on $BUILD_HOST"
    prune_devbuild_remote
    exit 0
  fi
  prepare_devbuild "$INVOKED_REPO" "$SHA"
  REPO="$DEVBUILD"
  BRANCH="goat2"
elif [[ -n "$BUILD_SHA" ]]; then
  # The remote half: serialise builds on this machine; the app is handed over in $OUT_ROOT/$OUT_TAG.
  if ! take_lock "$BUILD_LOCK" OWN_BUILD_LOCK; then
    echo "another Dev build is running on $(hostname -s) ($(cat "$BUILD_LOCK/owner" 2>/dev/null)): not building" >&2
    exit 1
  fi
  prepare_devbuild "$SOURCE_REPO" "$BUILD_SHA"
  SHA="$BUILD_SHA"
  REPO="$DEVBUILD"
  BRANCH="goat2"
else
  REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
  BRANCH="$(git -C "$REPO" rev-parse --abbrev-ref HEAD)"
  SHA="$(git -C "$REPO" rev-parse HEAD)"
fi
cd "$REPO"
# Builds share the machine with interactive work and other lanes.
renice -n 10 -p $$ >/dev/null

# 12 characters: v1 DesktopAppIdentity COMMIT_HASH_DISPLAY_LENGTH. Derived from the SHA read above.
COMMIT="${SHA:0:12}"
DIRTY=false
# Untracked files count too: cargo uses an untracked Cargo.lock, vite and tsc read untracked sources.
[[ -n "$(git status --porcelain)" ]] && DIRTY=true
DIRTY_MARK=""
[[ $DIRTY == true ]] && DIRTY_MARK="+dirty"
BUILD_NUMBER="$(git rev-list --count HEAD)"
APP_VERSION="${VERSION_ARG:-0.0.$BUILD_NUMBER}"
BUILT_AT="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
echo "==> $APP_NAME from $BRANCH $COMMIT$DIRTY_MARK"

# Before any build step: a Developer ID build that cannot sign here stops now, not after the compile.
signing_preflight "$REPO"
resolve_dev_identity "$REPO"

# Nightly and Stable bundle the Ed25519 release public key. Without it the updater refuses every feed entry
# ("release public key unavailable (fail-closed)", apps/desktop/src/updates/desktopUpdateBackend.ts), so a hand-built
# Nightly could never take an official update (P1 backlog 2026-12-03). The key is public and committed
# (apps/desktop/resources/release-public-key.pem, SHA-256 of its DER 34d5c0d985a1c0a0...); GOAT2_RELEASE_PUBLIC_KEY_FILE
# overrides it, as in the release workflow. Dev builds take it when present and build without it.
RELEASE_KEY_REQUIRED=0
[[ "$CHANNEL" == "nightly" || "$CHANNEL" == "stable" ]] && RELEASE_KEY_REQUIRED=1
if [[ -n "$RELEASE_KEY_FILE" && ! -f "$RELEASE_KEY_FILE" ]]; then
  # A named override that is missing is a mistake, never a reason to bundle another key.
  if [[ $RELEASE_KEY_REQUIRED == 1 ]]; then
    echo "GOAT2_RELEASE_PUBLIC_KEY_FILE names $RELEASE_KEY_FILE, which is not a file: not building $APP_NAME" >&2
    exit 1
  fi
  RELEASE_KEY_FILE=""
fi
if [[ -z "$RELEASE_KEY_FILE" && -f apps/desktop/resources/release-public-key.pem ]]; then
  RELEASE_KEY_FILE="$PWD/apps/desktop/resources/release-public-key.pem"
fi
if [[ $RELEASE_KEY_REQUIRED == 1 ]]; then
  if [[ -z "$RELEASE_KEY_FILE" || ! -s "$RELEASE_KEY_FILE" ]]; then
    echo "$APP_NAME needs the Ed25519 release public key to take updates, and $COMMIT has no Ed25519 release public key: commit apps/desktop/resources/release-public-key.pem or set GOAT2_RELEASE_PUBLIC_KEY_FILE. Not building." >&2
    exit 1
  fi
  # The rules of the app's loader (decodeEd25519PublicKeysToPem, desktopUpdateBackend.ts): at most 16 KiB, PEM
  # public key blocks and nothing else, every key Ed25519. Without node on PATH (the build needs it anyway) only
  # the size and the PEM header are checked here.
  KEY_BYTES="$(wc -c < "$RELEASE_KEY_FILE" | tr -d ' ')"
  if (( KEY_BYTES > 16384 )) || ! grep -q -- '-----BEGIN PUBLIC KEY-----' "$RELEASE_KEY_FILE"; then
    echo "$RELEASE_KEY_FILE is not a PEM public key of at most 16 KiB: not building $APP_NAME" >&2
    exit 1
  fi
  if command -v node >/dev/null 2>&1 && ! node -e '
    const fs = require("fs"), crypto = require("crypto");
    const text = fs.readFileSync(process.argv[1], "utf8").trim();
    const re = /-----BEGIN PUBLIC KEY-----[\s\S]+?-----END PUBLIC KEY-----/g;
    const blocks = text.match(re);
    if (!blocks || text.replace(re, "").trim() !== "") process.exit(1);
    for (const block of blocks) if (crypto.createPublicKey(block).asymmetricKeyType !== "ed25519") process.exit(1);
  ' "$RELEASE_KEY_FILE" 2>/dev/null; then
    echo "$RELEASE_KEY_FILE is not a PEM public key the app accepts (Ed25519 SPKI only): not building $APP_NAME" >&2
    exit 1
  fi
  echo "==> checks: release public key: $RELEASE_KEY_FILE"
fi

# AGENTS.md section 4 and 7, on the machine that builds: enough free space, and kache 2.4.0+ with its
# daemon and cache settings (disk-preflight.sh runs dev-machine-check.sh). Refuses before any build.
if [[ -x scripts/disk-preflight.sh && -x scripts/dev-machine-check.sh ]]; then
  echo "==> checks: disk-preflight on $(hostname -s)"
  scripts/disk-preflight.sh || { echo "disk-preflight refused on $(hostname -s): not building $APP_NAME" >&2; exit 1; }
elif [[ -x scripts/disk-preflight.sh ]]; then
  echo "==> checks: disk-preflight on $(hostname -s); $COMMIT predates scripts/dev-machine-check.sh, so kache is NOT checked"
  scripts/disk-preflight.sh || { echo "disk-preflight refused on $(hostname -s): not building $APP_NAME" >&2; exit 1; }
else
  echo "==> checks: $COMMIT has no scripts/disk-preflight.sh: free space and kache are NOT checked"
fi

echo "==> pnpm install"
pnpm install --frozen-lockfile
ELECTRON_PKG="$(cd apps/desktop && node -p 'require("path").dirname(require.resolve("electron/package.json"))')"
if [[ ! -d "$ELECTRON_PKG/dist/Electron.app" ]]; then
  echo "==> fetching Electron (postinstall did not run)"
  (cd "$ELECTRON_PKG" && node install.js)
fi

if [[ $RUN_TESTS == 1 ]]; then
  (
    scrub_test_env
    echo "==> checks: pnpm -r typecheck"
    if ! pnpm -r typecheck; then
      echo "typecheck failed on $BRANCH $COMMIT: not building $APP_NAME" >&2
      exit 1
    fi
    echo "==> checks: cargo test --workspace --locked"
    # Four test threads per binary (owner 2026-11-30): mac-studio also runs other lanes' gates, and slot-wait
    # tests timed out under that load with the default one thread per core. Fewer threads, never skipped tests.
    if ! RUST_TEST_THREADS="${RUST_TEST_THREADS:-4}" cargo test --workspace --locked; then
      echo "cargo test failed on $BRANCH $COMMIT: not building $APP_NAME" >&2
      exit 1
    fi

    # macOS real-watcher check (owner 2026-11-30): the real-FSEvents append test is #[ignore] on macOS by
    # default (FSEvents timing is machine-dependent), so the Dev gate runs it explicitly on its build Mac and a
    # real FSEvents regression still blocks the install. --include-ignored runs it ignored or not, and exactly
    # one test must pass, so a renamed or missing test fails here instead of passing with nothing run.
    FSEVENTS_TEST="files::tests::an_append_to_a_file_in_an_open_folder_is_reported_and_a_read_is_not"
    echo "==> checks: macOS real FSEvents ($FSEVENTS_TEST)"
    FSEVENTS_OUT="$(cargo test --locked -p goat2-host --lib "$FSEVENTS_TEST" -- --exact --include-ignored 2>&1)" || {
      printf '%s\n' "$FSEVENTS_OUT" | tail -n 30 >&2
      echo "the macOS real-FSEvents test failed on $BRANCH $COMMIT: not building $APP_NAME" >&2
      exit 1
    }
    grep -q 'test result: ok. 1 passed' <<<"$FSEVENTS_OUT" || {
      printf '%s\n' "$FSEVENTS_OUT" | tail -n 10 >&2
      echo "the macOS real-FSEvents test did not run exactly once ($FSEVENTS_TEST renamed?): not building $APP_NAME" >&2
      exit 1
    }
  ) || exit 1
else
  echo "==> checks: test suites skipped (fast Dev build; --with-tests runs typecheck, cargo test --workspace and FSEvents)"
fi

echo "==> goat2-host, goat2, goat2-acp-mcp-bridge, aside-acp, goat2-screen-cell, goat2-sandbox-exec (cargo build --release)"
# GOAT2_BUILD_VERSION stamps release builds to the exact release tag (matching `latest` for
# `goat2-host update` remote staging). Local Dev builds leave it empty so `server::version()`
# keeps `0.0.0+<sha12>` via GOAT2_BUILD_COMMIT (lane R-L, PRD /lifecycle).
BUILD_VERSION_ENV="${GOAT2_BUILD_VERSION:-}"
if [[ -z "$BUILD_VERSION_ENV" && -n "$VERSION_ARG" && "$CHANNEL" != "dev" ]]; then
  BUILD_VERSION_ENV="goat2-v$VERSION_ARG"
fi
# Nightly and Stable on Apple silicon build goat2-host in a step of its own with fat LTO (scripts/release/build-mac-host.sh),
# so the first step makes only the other binaries, with thin LTO. One codegen unit per crate in both steps: the host step
# reuses these dependencies, and goat2-host is about 21 MB larger with the default. Every other build makes all binaries at
# once with thin LTO. To turn fat LTO off, set the default below to off. That is the whole rollback.
FAT_LTO_HOST=on
# The variable overrides it for one build. Stable refuses that: it rebuilds a commit that a Nightly tested, so only the
# committed default may choose its form.
if [[ -n "${GOAT2_FAT_LTO_HOST:-}" && "$GOAT2_FAT_LTO_HOST" != "$FAT_LTO_HOST" ]]; then
  [[ "$GOAT2_FAT_LTO_HOST" == "on" || "$GOAT2_FAT_LTO_HOST" == "off" ]] || { echo "GOAT2_FAT_LTO_HOST must be on or off" >&2; exit 2; }
  if [[ "$CHANNEL" == "stable" ]]; then
    echo "::error::GOAT2_FAT_LTO_HOST=$GOAT2_FAT_LTO_HOST is not for Stable, whose goat2-host has the form its commit names ($FAT_LTO_HOST)." >&2
    exit 2
  fi
  FAT_LTO_HOST="$GOAT2_FAT_LTO_HOST"
fi
if [[ "$CHANNEL" == "dev" || "$(uname -m)" != "arm64" ]]; then
  FAT_LTO_HOST=off
elif [[ "$FAT_LTO_HOST" == "off" ]]; then
  echo "::warning::goat2-host is built with thin LTO, because fat LTO is switched off. It is larger."
fi
RELEASE_PROFILE_ARGS=()
FIRST_STEP_ARGS=()
# How an earlier build made its goat2-host (host-size.ts reads it).
rm -f target/release/goat2-host.form
if [[ "$FAT_LTO_HOST" == "on" ]]; then
  RELEASE_PROFILE_ARGS=(--config 'profile.release.codegen-units=1')
  FIRST_STEP_ARGS=(--bin goat2 --bin goat2-acp-mcp-bridge --bin aside-acp --bin goat2-screen-cell --bin goat2-sandbox-exec)
  # Both steps need much memory. They share one wait for normal memory pressure.
  GATE_START=$SECONDS
  bash "$REPO/scripts/release/build-mac-host.sh" --channel "$CHANNEL" --gate-only
  GATE_WAITED=$((SECONDS - GATE_START))
fi
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-13.0}"
# Scope size optimization to the macOS host package (goat2-host and goat2).
# Keep strip explicit here. With just the opt-level override, Cargo 1.95
# left the full symbol table in both executables on the release Mac.
# Nightly and Stable store smaller unwind tables (flags, reasons and off switch: scripts/release/unwind-flags.sh). Dev
# keeps the compiler's defaults.
if [[ "$CHANNEL" != "dev" ]]; then
  source "$REPO/scripts/release/unwind-flags.sh"
  add_unwind_flags "$(unwind_host_target)"
fi
GOAT2_BUILD_VERSION="$BUILD_VERSION_ENV" GOAT2_BUILD_COMMIT="$SHA" cargo build --release --locked \
  -p goat2-host -p goat2-acp-mcp-bridge -p goat2-aside-acp -p goat2-screen-cell -p goat2-sandbox \
  --config 'profile.release.package.goat2-host.opt-level="s"' \
  --config 'profile.release.package.goat2-host.strip="symbols"' \
  ${RELEASE_PROFILE_ARGS[@]+"${RELEASE_PROFILE_ARGS[@]}"} ${FIRST_STEP_ARGS[@]+"${FIRST_STEP_ARGS[@]}"}
if [[ "$FAT_LTO_HOST" == "on" ]]; then
  echo "==> goat2-host with fat LTO (scripts/release/build-mac-host.sh)"
  GOAT2_BUILD_VERSION="$BUILD_VERSION_ENV" GOAT2_BUILD_COMMIT="$SHA" bash "$REPO/scripts/release/build-mac-host.sh" --channel "$CHANNEL" --waited "$GATE_WAITED" -- \
    --config 'profile.release.package.goat2-host.opt-level="s"' \
    --config 'profile.release.package.goat2-host.strip="symbols"' \
    "${RELEASE_PROFILE_ARGS[@]}"
fi
HOST_BIN="$REPO/target/release/goat2-host"
# Wave A-3: thin CLI for inspecting and configuring a running local goat2-host (built alongside goat2-host).
CLI_BIN="$REPO/target/release/goat2"
# Lane P2-B: ACP agents reach GOAT tools through this stdio<->HTTP MCP proxy; the ACP driver looks
# for it beside the running goat2-host.
BRIDGE_BIN="$REPO/target/release/goat2-acp-mcp-bridge"
# Aside ACP bridge: shipped beside goat2-host so Aside works without manual binary setup.
ASIDE_ACP_BIN="$REPO/target/release/aside-acp"
[[ -f "$ASIDE_ACP_BIN" && ! -L "$ASIDE_ACP_BIN" ]] || { echo "aside-acp is missing at $ASIDE_ACP_BIN: not building $APP_NAME" >&2; exit 1; }
# Lane P3-S: the per-thread screen-cell child (goat_screen_run); the host resolves it beside goat2-host
# and answers "screen runtime unavailable" without it. Same cargo profile as the host.
SCREEN_CELL_BIN="$REPO/target/release/goat2-screen-cell"
# The sandbox launcher that starts agents behind the Vault fence; the host looks for it in its own folder.
SANDBOX_BIN="$REPO/target/release/goat2-sandbox-exec"
[[ -f "$SANDBOX_BIN" && ! -L "$SANDBOX_BIN" ]] || { echo "goat2-sandbox-exec is missing at $SANDBOX_BIN: not building $APP_NAME" >&2; exit 1; }
# Pen 2: Nightly and Stable ship the Release Pen node goat2-pen-rust, and its copy goat2-pen (the command people run), beside
# goat2-host (Contents/Resources/bin), where goat2-host looks for it first (crates/goat2-host-mesh/src/pen_links/transport.rs).
# The release workflow builds it with scripts/release/build-pen-rust.sh and passes its path in GOAT2_PEN_RUST_BIN; otherwise
# this build makes it the same way, stamped with the app version (an unstamped build says `pen dev` and is refused below).
# Dev runs the Dev Pen channel and bundles no Pen node.
PEN_BIN=""
if [[ "$CHANNEL" != "dev" ]]; then
  if [[ -n "${GOAT2_PEN_RUST_BIN:-}" ]]; then
    PEN_BIN="$GOAT2_PEN_RUST_BIN"
  else
    echo "==> goat2-pen-rust $APP_VERSION (scripts/release/build-pen-rust.sh, darwin arm64)"
    PEN_BIN="$REPO/target/release/goat2-pen-rust"
    rm -f "$PEN_BIN"
    bash scripts/release/build-pen-rust.sh --target host --version "$APP_VERSION" --out "$PEN_BIN"
  fi
  [[ -f "$PEN_BIN" && ! -L "$PEN_BIN" ]] || { echo "goat2-pen-rust is missing at $PEN_BIN: not building $APP_NAME" >&2; exit 1; }
fi
# remove_release_dsyms <release dir>: no .dSYM bundles (AGENTS.md disk hygiene). The workspace profiles set debug = false,
# so none should exist. This removes any a tool left beside the release executables, both the folders and cargo's links
# to them (cargo makes target/release/<bin>.dSYM a symlink to deps/<bin>-<hash>.dSYM). With GOAT2_KEEP_HOST_DSYM=1 it
# keeps target/release/goat2-host.dSYM and the folder that link resolves to. The release workflow sets it, archives
# them as goat2-host-<commit>.dSYM.zip and then deletes them. None of them enters the app: the bundle check below
# refuses any .dSYM in it. scripts/test-release-dsym-cleanup.sh runs this function.
remove_release_dsyms() {
  local dir keep_link="" keep_dir=""
  dir="$(cd "$1" 2>/dev/null && pwd -P)" || return 0
  if [[ "${GOAT2_KEEP_HOST_DSYM:-}" == 1 && -d "$dir/goat2-host.dSYM" ]]; then
    keep_link="$dir/goat2-host.dSYM"
    keep_dir="$(cd "$keep_link" && pwd -P)"
  fi
  # An empty keep path matches no path, so without GOAT2_KEEP_HOST_DSYM=1 every .dSYM goes.
  find "$dir" -maxdepth 2 -name '*.dSYM' \( -type d -o -type l \) -prune ! -path "$keep_link" ! -path "$keep_dir" \
    -exec rm -rf {} + 2>/dev/null || true
}
remove_release_dsyms "$REPO/target/release"
# Kept symbols must name source lines, not only functions. This stops the release before the app is packaged.
if [[ "${GOAT2_KEEP_HOST_DSYM:-}" == 1 ]]; then
  bash scripts/release/check-host-dsym.sh "$HOST_BIN"
fi

echo "==> apps/web (vite build)"
# Packaged assets must resolve relative to the renderer's document URL.
pnpm --filter @goat2/web build --base=./
# The browser extension people load from a folder. An older commit cannot package it.
EXTENSION_ZIP=""
if [[ -f apps/chrome-extension/scripts/package-cws.mjs ]]; then
  echo "==> apps/chrome-extension (goat-browser-bridge.zip)"
  pnpm --filter @goat2/chrome-extension package:cws
  EXTENSION_ZIP=apps/chrome-extension/dist-cws/goat-browser-bridge.zip
fi
echo "==> apps/desktop (rolldown bundle)"
rm -rf apps/desktop/dist
pnpm --filter @goat2/desktop build
# Lane P3-B slice 2a: dist carries @goat2/secret-redaction compiled from packages/secret-redaction; the shipped
# rules.json must equal the package's and dist code must resolve that copy.
(cd apps/desktop && node --test src/preview/secretRedactionDist.test.ts)
# Stage the native engine for the host's speech worker.
echo "==> native speech engine"
SPEECH_ENGINE_DEPLOY="$REPO/build/speech-engine-deploy"
"$REPO/scripts/stage-speech-engine.sh" "$SPEECH_ENGINE_DEPLOY"

# Lane P3-T terminal: herdr-core `hc`, run by goat2-host (terminal::paths looks beside goat2-host,
# so Contents/Resources/bin/hc). The release tarball is fetched over HTTPS only and must match the
# SHA-256 pinned below for this machine's target, copied from
# https://releases.herdr.dev/core/0.1.23/manifest.json; a target without a pinned SHA-256 refuses
# to build (fail-closed). A version bump updates HC_VERSION and every SHA-256 row from that version's
# manifest.json. The version must equal goat2-host terminal::HC_PINNED_VERSION. Apache-2.0: LICENSE
# and THIRD-PARTY-NOTICES ship beside it. Cached outside the build worktree (which is cleaned each build).
HC_VERSION="0.1.23"
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) HC_TARGET="macos-aarch64" ;;
  *) HC_TARGET="" ;;
esac
# The Dev app bundles darwin arm64 binaries only (goat2-pen above), so only macos-aarch64 is pinned.
case "$HC_TARGET" in
  macos-aarch64) HC_SHA256="42627cb9328d181b80aaa82f64e4f404fd7df12f9f8c723269d7208d5ea76d09" ;;
  *) echo "herdr-core $HC_VERSION has no pinned SHA-256 for $(uname -s) $(uname -m): not building" >&2; exit 1 ;;
esac
HC_URL="https://releases.herdr.dev/core/$HC_VERSION/herdr-core-$HC_TARGET.tar.gz"
echo "==> herdr-core hc $HC_VERSION ($HC_TARGET)"
HC_PINNED="$(sed -n 's/^pub const HC_PINNED_VERSION: &str = "\(.*\)";$/\1/p' crates/goat2-host-terminal/src/terminal/mod.rs)"
[[ "$HC_PINNED" == "$HC_VERSION" ]] \
  || { echo "goat2-host pins hc '$HC_PINNED', this script bundles $HC_VERSION: not building" >&2; exit 1; }
HC_CACHE="$HOME/Library/Caches/goat2-devbuild"
HC_TARBALL="$HC_CACHE/herdr-core-$HC_VERSION-$HC_TARGET.tar.gz"
mkdir -p "$HC_CACHE"
if [[ ! -f "$HC_TARBALL" || "$(shasum -a 256 "$HC_TARBALL" | cut -d' ' -f1)" != "$HC_SHA256" ]]; then
  rm -f "$HC_TARBALL" "$HC_TARBALL.part"
  curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 --retry-delay 2 "$HC_URL" -o "$HC_TARBALL.part" \
    || { rm -f "$HC_TARBALL.part"; echo "herdr-core $HC_VERSION download failed: not building" >&2; exit 1; }
  [[ "$(shasum -a 256 "$HC_TARBALL.part" | cut -d' ' -f1)" == "$HC_SHA256" ]] \
    || { rm -f "$HC_TARBALL.part"; echo "herdr-core $HC_VERSION download does not match its pinned SHA-256: not building" >&2; exit 1; }
  mv -f "$HC_TARBALL.part" "$HC_TARBALL"
fi
[[ "$(shasum -a 256 "$HC_TARBALL" | cut -d' ' -f1)" == "$HC_SHA256" ]] \
  || { echo "herdr-core $HC_VERSION download does not match its pinned SHA-256: not building" >&2; exit 1; }
HC_STAGE="$REPO/build/herdr-core"
rm -rf "$HC_STAGE"
mkdir -p "$HC_STAGE"
tar -xzf "$HC_TARBALL" -C "$HC_STAGE" herdr-core LICENSE THIRD-PARTY-NOTICES

# Lane P3-U computer use: goat-cu's cua-driver, the release asset goat2-host pins (cua/pin.rs).
# scripts/fetch-cua-driver.sh downloads it from the public release repo goat-si/goat-cu (no credentials) and
# proves it (the release's SHA256SUMS, the pinned sha256, its SLSA build attestation from goat-ci at the pinned
# commit, checked offline from the mirrored bundle, and its --version; needs gh) and prints its path.
# Since G36 the driver ships only inside the computer use helper below (its Contents/Resources/cua-driver):
# a packaged goat2-host runs computer use only through that helper and never an inherited GOAT2_CUA_DRIVER. MIT: LICENSE and THIRD_PARTY_NOTICES.md ship in the helper (Resources/notices). Cached
# in fetch-cua-driver.sh's own folder (~/.cache/goat2/cua-driver/<version>/<platform>); it re-checks a cached
# copy every build.
CUA_DRIVER_VERSION="$(sed -n 's/^pub const DRIVER_VERSION: \&str = "\(.*\)";$/\1/p' crates/goat2-host-cua/src/cua/pin.rs)"
echo "==> goat-cu cua-driver $CUA_DRIVER_VERSION"
CUA_DRIVER_BIN="$("$REPO/scripts/fetch-cua-driver.sh")" \
  || { echo "the pinned cua-driver could not be fetched and proved: not building $APP_NAME" >&2; exit 1; }
[[ -x "$CUA_DRIVER_BIN" ]] || { echo "fetch-cua-driver.sh printed no executable ($CUA_DRIVER_BIN): not building $APP_NAME" >&2; exit 1; }
# Lane P3-U computer use helper (G36, owner 2026-12-01): "GOAT 2 Computer Use (Dev)" holds computer
# use's Accessibility and Screen Recording grants and runs the pinned driver as its child (v1's GOAT
# Computer Use.app, ADR-0023). scripts/build-computer-use-helper.sh builds it from
# apps/desktop/native/computer-use-helper, signs it with the identity resolved above (its designated
# requirement is anchored to that team, so macOS keeps one privacy entry across rebuilds; ad-hoc when
# there is none), and caches it by input hash in ~/.cache/goat2/computer-use-helper/<channel>/, so an
# unchanged helper keeps its signature across GOAT 2 (Dev) rebuilds. It runs in place from
# Contents/Helpers and is never re-signed by the app signing below.
echo "==> computer use helper"
# Match the darwin-arm64 app. The helper builder thins the pinned driver and
# cursor theme and compiles the launcher for this slice before signing.
HELPER_SIGN_ARGS=(--channel "$CHANNEL" --arch arm64)
if [[ "$SIGN_IDENTITY_ARG" == "-" ]]; then
  HELPER_SIGN_ARGS+=(--ad-hoc)
elif [[ -n "$SIGN_IDENTITY_ARG" && "$SIGN_IDENTITY_ARG" != "auto" ]]; then
  HELPER_SIGN_ARGS+=(--identity "$SIGN_IDENTITY_ARG")
fi
CU_HELPER="$("$REPO/scripts/build-computer-use-helper.sh" "${HELPER_SIGN_ARGS[@]}")" \
  || { echo "the computer use helper could not be built: not building $APP_NAME" >&2; exit 1; }
CU_HELPER_NAME="$(basename "$CU_HELPER")"
CU_HELPER_CDHASH="$(codesign -dvvv "$CU_HELPER" 2>&1 | sed -n 's/^CDHash=//p')"
[[ -n "$CU_HELPER_CDHASH" ]] || { echo "the computer use helper has no code directory hash: not building $APP_NAME" >&2; exit 1; }

OUT="$REPO/build/goat2-$CHANNEL"
APP="$OUT/$APP_NAME.app"
echo "==> assembling $APP"
rm -rf "$OUT"
mkdir -p "$OUT"
ditto "$ELECTRON_PKG/dist/Electron.app" "$APP"
plist() { /usr/libexec/PlistBuddy -c "$1" "$2"; }
# Set a top-level string key, adding it when missing (Electron's helper plists omit some). plutil
# takes the value as one argument, so quotes and apostrophes in it are safe (PlistBuddy's command
# parser is not, and it exits 0 on a parse error).
plist_set() { plutil -replace "$1" -string "$2" "$3"; }

# Main executable and helpers carry the app name: Electron looks for "<executable> Helper*.app".
mv "$APP/Contents/MacOS/Electron" "$APP/Contents/MacOS/$APP_NAME"
INFO="$APP/Contents/Info.plist"
plist "Set :CFBundleExecutable $APP_NAME" "$INFO"
plist "Set :CFBundleIdentifier $BUNDLE_ID" "$INFO"
plist "Set :CFBundleName $APP_NAME" "$INFO"
plist "Set :CFBundleDisplayName $APP_NAME" "$INFO"
plist "Set :CFBundleShortVersionString $APP_VERSION" "$INFO"
plist "Set :CFBundleVersion $BUILD_NUMBER" "$INFO"
plutil -replace ElectronSquirrelPreventDowngrades -bool true "$INFO"
plist "Delete :ElectronAsarIntegrity" "$INFO" 2>/dev/null || true
# Full SHA (review devbuild-3); the 12-character form is for display only.
plist "Add :GOAT2Commit string $SHA" "$INFO"
plist "Add :GOAT2Dirty bool $DIRTY" "$INFO"
plist "Add :GOAT2Branch string $BRANCH" "$INFO"
plist "Add :GOAT2ComputerUseHelperCDHash string $CU_HELPER_CDHASH" "$INFO"
plist "Add :GOAT2CuaDriverVersion string $CUA_DRIVER_VERSION" "$INFO"
# Info.plist keys lifted from v1 scripts/build-desktop-artifact.ts (mac.extendInfo, mac.protocols)
# and scripts/lib/mac-command-usage-descriptions.ts, with "GOAT" read as this app. Left out: the
# web-browser document types and http/https handlers (no in-app browser in GOAT 2 yet) and the
# screen-capture prompt (no window capture shortcut).
# macOS 26 offers Messages/Mail codes in every text field unless opted out.
plist "Add :NSAutoFillRequiresTextContentTypeForOneTimeCodeOnMac bool true" "$INFO"
plist_set NSLocalNetworkUsageDescription "GOAT 2 connects to devices on your local network for remote environments and commands run by terminals and coding agents." "$INFO"
plist_set NSCalendarsUsageDescription "Commands you run in GOAT 2 may need access to your calendars." "$INFO"
plist_set NSCalendarsFullAccessUsageDescription "Commands you run in GOAT 2 may need to read and write your calendar events." "$INFO"
plist_set NSCalendarsWriteOnlyAccessUsageDescription "Commands you run in GOAT 2 may need to add events to your calendars." "$INFO"
plist_set NSMicrophoneUsageDescription "GOAT 2 uses this Mac's microphone for commands run by terminals and coding agents. After you allow access, those commands can record without asking again." "$INFO"
plist_set LSMinimumSystemVersion "13.5" "$INFO"
# macOS shows an iPhone or iPad on USB (iOS and iPadOS 17 to 26) as a camera, and charges the capture tool the host
# starts to this app. The last sentence is as true here as for the microphone: the grant covers those commands too.
plist_set NSCameraUsageDescription "GOAT 2 uses camera access to show the screen of an iPhone or iPad connected by USB (iOS or iPadOS 17 to 26). After you allow access, commands run by terminals and coding agents can also use the camera without asking again." "$INFO"
# macOS shows this when a command first controls another app (osascript and Finder, for example). It needs the Apple Events
# entitlement too (entitlements.mac.plist): without that macOS refuses and never asks. The snapshot part is
# apps/desktop/src/snapShot/macContext.ts.
plist_set NSAppleEventsUsageDescription "Commands run by terminals and coding agents in GOAT 2 may need to control other apps, such as Finder. After you allow an app, those commands can control it without asking again. GOAT 2 also asks System Events what the front window shows when you take a snapshot." "$INFO"
# Links to the app's own origin (goat2-dev://app/..., goat2-nightly://app/..., or goat2://app/...) open in this app (apps/desktop/src/main.ts).
plist "Delete :CFBundleURLTypes" "$INFO" 2>/dev/null || true
plist "Add :CFBundleURLTypes array" "$INFO"
plist "Add :CFBundleURLTypes:0 dict" "$INFO"
plist "Add :CFBundleURLTypes:0:CFBundleURLName string $APP_NAME" "$INFO"
plist "Add :CFBundleURLTypes:0:CFBundleURLSchemes array" "$INFO"
plist "Add :CFBundleURLTypes:0:CFBundleURLSchemes:0 string $APP_SCHEME" "$INFO"
for helper in "$APP/Contents/Frameworks/Electron Helper"*.app; do
  suffix="$(basename "$helper" .app)"
  suffix="${suffix#Electron Helper}"            # "", " (GPU)", " (Plugin)", " (Renderer)"
  name="$APP_NAME Helper$suffix"
  mv "$helper/Contents/MacOS/Electron Helper$suffix" "$helper/Contents/MacOS/$name"
  hinfo="$helper/Contents/Info.plist"
  plist_set CFBundleExecutable "$name" "$hinfo"
  plist_set CFBundleName "$name" "$hinfo"
  id_suffix=""
  [[ -n "$suffix" ]] && id_suffix=".$(echo "$suffix" | tr -d ' ()' | tr '[:upper:]' '[:lower:]')"
  plist_set CFBundleIdentifier "$BUNDLE_ID.helper$id_suffix" "$hinfo"
  plist "Delete :CFBundleDisplayName" "$hinfo" 2>/dev/null || true
  mv "$helper" "$APP/Contents/Frameworks/$name.app"
done

RES="$APP/Contents/Resources"
rm -f "$RES/default_app.asar"
mkdir -p "$RES/bin"
# App icon: the GOAT bot head (assets/goat2, owner 2026-11-30), not Electron's default.
cp "$ICON_DIR/goat2.icns" "$RES/goat2.icns"
rm -f "$RES/electron.icns"
plist "Set :CFBundleIconFile goat2.icns" "$INFO"
# Stage and pack the application into Resources/app.asar + stamp ElectronAsarIntegrity so
# OnlyLoadAppFromAsar and EnableEmbeddedAsarIntegrityValidation verify the bundle at startup.
APP_STAGE="$OUT/app-stage"
rm -rf "$APP_STAGE"
mkdir -p "$APP_STAGE"
cp "$ICON_DIR/goat2-512.png" "$APP_STAGE/icon.png"
cp -R apps/desktop/dist "$APP_STAGE/dist"
cp -R apps/web/dist "$APP_STAGE/web"
cat > "$APP_STAGE/package.json" <<EOF
{ "name": "goat2-$CHANNEL", "productName": "$APP_NAME", "version": "$APP_VERSION", "type": "module", "main": "dist/main.js" }
EOF
# build-info.json (read by apps/desktop/src/main.ts): the shared writer runs the goat2-host it bundles and records
# the version it reports as hostVersion, refusing a binary built from other stamps (write-build-info.ts).
INSPECT_JSON=false
[[ "$GOAT2_DEV_INSPECT" == "1" ]] && INSPECT_JSON=true
if [[ -f apps/desktop/scripts/write-build-info.ts ]]; then
  node apps/desktop/scripts/write-build-info.ts --out "$APP_STAGE/build-info.json" \
    --sha "$SHA" --branch "$BRANCH" --dirty "$DIRTY" --built-at "$BUILT_AT" \
    --inspect "$INSPECT_JSON" --channel "$CHANNEL" \
    --host-binary "$HOST_BIN" --build-version "$BUILD_VERSION_ENV" --verify exec
else
  echo "==> build-info: $COMMIT predates apps/desktop/scripts/write-build-info.ts: hostVersion is NOT recorded"
  cat > "$APP_STAGE/build-info.json" <<EOF
{ "commit": "$COMMIT", "sha": "$SHA", "branch": "$BRANCH", "dirty": $DIRTY, "builtAt": "$BUILT_AT", "inspect": $INSPECT_JSON, "channel": "$CHANNEL" }
EOF
fi
echo "==> packing Resources/app.asar + ElectronAsarIntegrity"
node apps/desktop/scripts/pack-app-asar.ts "$APP_STAGE" "$RES/app.asar" --info-plist "$INFO" --key Resources/app.asar
rm -rf "$APP_STAGE"
cp "$HOST_BIN" "$RES/bin/goat2-host"
cp "$CLI_BIN" "$RES/bin/goat2"
cp "$BRIDGE_BIN" "$RES/bin/goat2-acp-mcp-bridge"
cp "$ASIDE_ACP_BIN" "$RES/bin/aside-acp"
cp "$SCREEN_CELL_BIN" "$RES/bin/goat2-screen-cell"
install -m 755 "$SANDBOX_BIN" "$RES/bin/goat2-sandbox-exec"
if [[ -n "$PEN_BIN" ]]; then
  # Before signing: sign-macos-ad-hoc.ts signs every Contents/Resources/bin file with the app's identity, hardened
  # runtime and a timestamp, and the app's seal (then notarization) covers it.
  install -m 755 "$PEN_BIN" "$RES/bin/goat2-pen-rust"
  install -m 755 "$PEN_BIN" "$RES/bin/goat2-pen"
fi
xcrun swiftc -O -gnone -target "$(uname -m)-apple-macos13.0" \
  -framework Foundation -framework AppKit -framework AuthenticationServices -framework Security \
  apps/desktop/native/passkey-helper/*.swift -o "$OUT/goat2-passkey-helper"
install -m 755 "$OUT/goat2-passkey-helper" "$RES/bin/goat2-passkey-helper"
rm -f "$OUT/goat2-passkey-helper"
# Follows an app moved while its update waits, then runs the swap script (updates/updateSupervisor.ts).
xcrun swiftc -O -gnone -target "$(uname -m)-apple-macos13.0" -framework Foundation \
  apps/desktop/native/update-supervisor/main.swift apps/desktop/native/update-supervisor/Relocation.swift \
  -o "$OUT/goat2-update-supervisor"
install -m 755 "$OUT/goat2-update-supervisor" "$RES/bin/goat2-update-supervisor"
rm -f "$OUT/goat2-update-supervisor"
# Reads the app's own notification settings inside its main process (src/notifications/macNotificationSettings.ts). A Node-API
# add-on: its napi_* symbols come from the app that loads it.
xcrun clang -bundle -fobjc-arc -fvisibility=hidden -O2 -Wall -Werror -target "$(uname -m)-apple-macos13.0" \
  -framework Foundation -framework UserNotifications -framework Intents -undefined dynamic_lookup \
  apps/desktop/native/notification-status/NotificationStatus.m -o "$OUT/goat2-notification-status.node"
install -m 755 "$OUT/goat2-notification-status.node" "$RES/bin/goat2-notification-status.node"
rm -f "$OUT/goat2-notification-status.node"
# Finishes an open Korean syllable before a Command key reaches a page (src/window/openSyllable.ts). A Node-API add-on as well.
xcrun clang -bundle -fobjc-arc -fvisibility=hidden -O2 -Wall -Werror -target "$(uname -m)-apple-macos13.0" \
  -framework AppKit -framework Carbon -undefined dynamic_lookup \
  apps/desktop/native/open-syllable/OpenSyllable.m -o "$OUT/goat2-open-syllable.node"
install -m 755 "$OUT/goat2-open-syllable.node" "$RES/bin/goat2-open-syllable.node"
rm -f "$OUT/goat2-open-syllable.node"
# Host.app: a background-only bundle (LSBackgroundOnly) whose launcher checks in with LaunchServices and then
# execs Contents/Resources/bin/goat2-host in place (apps/desktop/native/host-launcher/main.swift, started by
# apps/desktop/src/backend/hostLaunch.ts). macOS 27 gives a program without a bundle of its own (an agent's
# headless Chromium) the identity of its nearest registered ancestor: through this launcher that is Host.app
# (no Dock tile) instead of the app, while the host keeps its pid, path, signature and the app as responsible process.
HOST_APP="$APP/Contents/Frameworks/$APP_NAME Host.app"
mkdir -p "$HOST_APP/Contents/MacOS"
xcrun swiftc -O -gnone -target "$(uname -m)-apple-macos13.0" -framework AppKit \
  apps/desktop/native/host-launcher/main.swift -o "$HOST_APP/Contents/MacOS/$APP_NAME Host"
HOST_INFO="$HOST_APP/Contents/Info.plist"
cat > "$HOST_INFO" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSBackgroundOnly</key><true/>
<key>LSMinimumSystemVersion</key><string>13.5</string>
</dict></plist>
PLIST
plist_set CFBundleExecutable "$APP_NAME Host" "$HOST_INFO"
plist_set CFBundleIdentifier "$BUNDLE_ID.host" "$HOST_INFO"
plist_set CFBundleName "$APP_NAME Host" "$HOST_INFO"
plist_set CFBundleShortVersionString "$APP_VERSION" "$HOST_INFO"
plist_set CFBundleVersion "$BUILD_NUMBER" "$HOST_INFO"
install -m 755 "$HC_STAGE/herdr-core" "$RES/bin/hc"
mkdir -p "$RES/herdr-core"
cp "$HC_STAGE/LICENSE" "$HC_STAGE/THIRD-PARTY-NOTICES" "$RES/herdr-core/"
# Every third-party license in one file. The release makes it once for all its packages and names it in
# GOAT2_THIRD_PARTY_NOTICES_FILE; another Nightly or Stable build makes its own. A Dev app
# is not given to anyone, so it goes without rather than need Go.
NOTICES_FILE="${GOAT2_THIRD_PARTY_NOTICES_FILE:-}"
if [[ -z "$NOTICES_FILE" && "$CHANNEL" != dev ]]; then
  NOTICES_FILE="$OUT/THIRD-PARTY-NOTICES.txt"
  node scripts/release/third-party-notices.ts --out "$NOTICES_FILE"
fi
[[ -z "$NOTICES_FILE" ]] || install -m 644 "$NOTICES_FILE" "$RES/THIRD-PARTY-NOTICES.txt"
[[ -z "$EXTENSION_ZIP" ]] || install -m 644 "$EXTENSION_ZIP" "$RES/goat-browser-bridge.zip"
mkdir -p "$APP/Contents/Helpers"
ditto "$CU_HELPER" "$APP/Contents/Helpers/$CU_HELPER_NAME"
ditto "$SPEECH_ENGINE_DEPLOY" "$RES/bin/speech-engine"
# No Node runtime in the app (about 140 MB): no Node helper ships since forge Step 6B (#5188) and Node Exit EH-2
# (#5211) (scripts/verify-electron-fuses.ts BUNDLED_NODE_HELPERS is empty), and nothing in the app or its host
# starts Contents/Resources/node/bin/node. The server archive has none either.

echo "==> Electron fuses (7 security locks; Node inspector off unless a Dev build sets GOAT2_DEV_INSPECT=1)"
node apps/desktop/scripts/set-electron-fuses.ts "$APP"

if [[ -n "$RELEASE_KEY_FILE" && -f "$RELEASE_KEY_FILE" ]]; then
  cp "$RELEASE_KEY_FILE" "$RES/release-public-key.pem"
elif [[ $RELEASE_KEY_REQUIRED == 1 ]]; then
  echo "$RELEASE_KEY_FILE disappeared during the build: $APP_NAME would ship without its release public key" >&2
  exit 1
fi

echo "==> Stage 1: macOS pre-signing (@electron/osx-sign + goat2-host, ${SIGN_IDENTITY_ARG:-release Developer ID auto}, 5-plist minimal entitlements)"
SIGN_APP_ARGS=("$APP")
if [[ "$SIGN_IDENTITY_ARG" == "-" ]]; then
  SIGN_APP_ARGS+=(--ad-hoc)
elif [[ -n "$SIGN_IDENTITY_ARG" && "$SIGN_IDENTITY_ARG" != "auto" ]]; then
  SIGN_APP_ARGS+=(--identity "$SIGN_IDENTITY_ARG")
fi
node apps/desktop/scripts/sign-macos-ad-hoc.ts "${SIGN_APP_ARGS[@]}"
codesign --verify --deep --strict "$APP"

# Stage 2 (P14-7): run the Stage 1 signed, fused app once with GOAT2_WARM_COMPILE_CACHE=prepare
# (normal Electron main process; RunAsNode stays off, never ELECTRON_RUN_AS_NODE) to build
# Contents/Resources/node-compile-cache/ before Stage 3 seals it into _CodeSignature/CodeResources.
# The run needs no window server: it also works from SSH (Background session), as on the remote build Mac.
PREPARED_COMPILE_CACHE=0
if [[ -f apps/desktop/scripts/prepare-compile-cache.ts ]] && grep -q -- 'isMainModule' apps/desktop/scripts/prepare-compile-cache.ts; then
  echo "==> Stage 2: preparing main-process compile cache (GOAT2_WARM_COMPILE_CACHE=prepare)"
  if [[ -f "$ELECTRON_PKG/dist/version" ]]; then
    ELECTRON_VERSION="$(tr -d '[:space:]' < "$ELECTRON_PKG/dist/version")"
  else
    ELECTRON_VERSION="$(node -p 'require(process.argv[1]).version' "$ELECTRON_PKG/package.json")"
  fi
  PREPARE_RC=0
  PREPARE_OUT="$(node apps/desktop/scripts/prepare-compile-cache.ts \
    --platform darwin --arch arm64 \
    --app "$APP" --exe "$APP_NAME" \
    --version "$APP_VERSION" --commit "$COMMIT" \
    --electron-version "$ELECTRON_VERSION")" || PREPARE_RC=$?
  # Unregister the staged build bundle even on failure so LaunchServices never routes deep links to build/goat2-<channel>.
  LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
  if [[ -x "$LSREGISTER" ]]; then
    "$LSREGISTER" -u "$APP" >/dev/null 2>&1 || true
  fi
  [[ -n "$PREPARE_OUT" ]] && printf '%s\n' "$PREPARE_OUT"
  if [[ $PREPARE_RC -ne 0 ]]; then
    exit "$PREPARE_RC"
  fi
  if [[ "$PREPARE_OUT" == *"prepared compile cache: "*" entries"* ]]; then
    PREPARED_COMPILE_CACHE=1
  elif [[ "$PREPARE_OUT" == *"prepared compile cache skipped:"* ]]; then
    if [[ "$CHANNEL" != "dev" ]]; then
      echo "Stage 2 compile cache prepare was skipped for $APP_NAME ($CHANNEL): release builds require a native arm64 prepared cache" >&2
      exit 1
    fi
  else
    echo "Stage 2 compile cache prepare produced unexpected output: $PREPARE_OUT" >&2
    exit 1
  fi
else
  echo "==> Stage 2: $COMMIT predates the macOS prepare-compile-cache CLI: skipping"
fi

if [[ $PREPARED_COMPILE_CACHE == 1 ]]; then
  echo "==> Stage 3: macOS final re-signing (sealing Contents/Resources/node-compile-cache into _CodeSignature/CodeResources)"
  node apps/desktop/scripts/sign-macos-ad-hoc.ts "${SIGN_APP_ARGS[@]}"
fi
codesign --verify --deep --strict "$APP"
codesign --verify --strict "$RES/bin/goat2-host"
codesign --verify --strict "$HOST_APP"
codesign --verify --strict "$RES/bin/goat2-passkey-helper"
codesign --verify --strict "$RES/bin/goat2-update-supervisor"
codesign --verify --strict "$RES/bin/goat2-notification-status.node"
codesign --verify --strict "$RES/bin/goat2-open-syllable.node"
[[ -x "$RES/bin/goat2" ]] && codesign --verify --strict "$RES/bin/goat2"
APP_TEAM="$(codesign -dvvv "$APP" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
if [[ "$CHANNEL" == "nightly" || "$CHANNEL" == "stable" ]]; then
  RELEASE_TEAM="$(read_release_team "$REPO")" || exit 1
  if [[ "$APP_TEAM" != "$RELEASE_TEAM" ]]; then
    echo "$APP_NAME ($CHANNEL) requires Developer ID team $RELEASE_TEAM, got TeamIdentifier '${APP_TEAM:-none}': refusing ad-hoc or unsigned build" >&2
    exit 1
  fi
fi
# goat2-host accepts a team-signed computer use helper only from its own app's team (Dev: any team).
CU_HELPER_TEAM="$(codesign -dvvv "$APP/Contents/Helpers/$CU_HELPER_NAME" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
if [[ -n "$APP_TEAM" && "$APP_TEAM" != "not set" && "$CU_HELPER_TEAM" != "$APP_TEAM" ]]; then
  echo "$CU_HELPER_NAME TeamIdentifier '${CU_HELPER_TEAM:-none}' does not match $APP_NAME TeamIdentifier '$APP_TEAM': goat2-host would refuse it, not installing" >&2
  exit 1
fi
PASSKEY_TEAM="$(codesign -dvvv "$RES/bin/goat2-passkey-helper" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
if [[ -n "$APP_TEAM" && "$APP_TEAM" != "not set" && "$PASSKEY_TEAM" != "$APP_TEAM" ]]; then
  echo "goat2-passkey-helper TeamIdentifier '$PASSKEY_TEAM' does not match $APP_NAME TeamIdentifier '$APP_TEAM': not installing" >&2
  exit 1
fi
SUPERVISOR_TEAM="$(codesign -dvvv "$RES/bin/goat2-update-supervisor" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
if [[ -n "$APP_TEAM" && "$APP_TEAM" != "not set" && "$SUPERVISOR_TEAM" != "$APP_TEAM" ]]; then
  echo "goat2-update-supervisor TeamIdentifier '$SUPERVISOR_TEAM' does not match $APP_NAME TeamIdentifier '$APP_TEAM': not installing" >&2
  exit 1
fi
# Library validation refuses an add-on of another team, and what it does would be missing without an error that a person sees.
for ADDON in goat2-notification-status.node goat2-open-syllable.node; do
  ADDON_TEAM="$(codesign -dvvv "$RES/bin/$ADDON" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
  if [[ -n "$APP_TEAM" && "$APP_TEAM" != "not set" && "$ADDON_TEAM" != "$APP_TEAM" ]]; then
    echo "$ADDON TeamIdentifier '$ADDON_TEAM' does not match $APP_NAME TeamIdentifier '$APP_TEAM': not installing" >&2
    exit 1
  fi
done
HOST_TEAM="$(codesign -dvvv "$RES/bin/goat2-host" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
if [[ -n "$APP_TEAM" && "$APP_TEAM" != "not set" && "$HOST_TEAM" != "$APP_TEAM" ]]; then
  echo "goat2-host TeamIdentifier '$HOST_TEAM' does not match $APP_NAME TeamIdentifier '$APP_TEAM': not installing" >&2
  exit 1
fi
HOST_APP_TEAM="$(codesign -dvvv "$HOST_APP" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
if [[ -n "$APP_TEAM" && "$APP_TEAM" != "not set" && "$HOST_APP_TEAM" != "$APP_TEAM" ]]; then
  echo "$APP_NAME Host.app TeamIdentifier '$HOST_APP_TEAM' does not match $APP_NAME TeamIdentifier '$APP_TEAM': not installing" >&2
  exit 1
fi
CLI_TEAM="$(codesign -dvvv "$RES/bin/goat2" 2>&1 | sed -n 's/^TeamIdentifier=//p')"
if [[ -n "$APP_TEAM" && "$APP_TEAM" != "not set" && "$CLI_TEAM" != "$APP_TEAM" ]]; then
  echo "goat2 TeamIdentifier '$CLI_TEAM' does not match $APP_NAME TeamIdentifier '$APP_TEAM': not installing" >&2
  exit 1
fi
# Both Pen 2 nodes and the sandbox launcher: signed by the app's team, with hardened runtime on Nightly and Stable.
for PEN_NAME in ${PEN_BIN:+goat2-pen goat2-pen-rust} goat2-sandbox-exec aside-acp; do
  codesign --verify --strict "$RES/bin/$PEN_NAME"
  PEN_SIG="$(codesign -dvvv "$RES/bin/$PEN_NAME" 2>&1)"
  PEN_TEAM="$(printf '%s\n' "$PEN_SIG" | sed -n 's/^TeamIdentifier=//p')"
  if [[ -n "$APP_TEAM" && "$APP_TEAM" != "not set" && "$PEN_TEAM" != "$APP_TEAM" ]]; then
    echo "$PEN_NAME TeamIdentifier '$PEN_TEAM' does not match $APP_NAME TeamIdentifier '$APP_TEAM': not installing" >&2
    exit 1
  fi
  if [[ "$CHANNEL" == "nightly" || "$CHANNEL" == "stable" ]] && ! grep -qE '^CodeDirectory .*flags=0x[0-9a-f]*\(.*runtime' <<<"$PEN_SIG"; then
    echo "$PEN_NAME is not signed with hardened runtime: not installing $APP_NAME" >&2
    exit 1
  fi
done

echo "==> verifying Electron fuses, ASAR integrity, and 5-plist minimal entitlements"
VERIFY_FUSES_ARGS=(--app "$APP")
[[ "$GOAT2_DEV_INSPECT" == "1" ]] && VERIFY_FUSES_ARGS+=(--allow-dev-inspect)
node scripts/verify-electron-fuses.ts "${VERIFY_FUSES_ARGS[@]}"
if [[ "$GOAT2_DEV_INSPECT" != "1" ]]; then
  if [[ -f scripts/release/audit-electron-fuses.ts ]]; then
    AUDIT_FUSES_ARGS=(--platform mac --app "$APP")
    if [[ "$CHANNEL" == "nightly" || "$CHANNEL" == "stable" ]]; then
      AUDIT_FUSES_ARGS+=(--require-signed --team "$RELEASE_TEAM")
    fi
    node scripts/release/audit-electron-fuses.ts "${AUDIT_FUSES_ARGS[@]}"
  else
    echo "==> checks: $COMMIT predates scripts/release/audit-electron-fuses.ts: skipping post-sign fuse audit"
  fi
fi

echo "==> checks: speech worker loads the signed native engine"
SPEECH_CHECK="$(printf '%s\n' '{"id":1,"kind":"probe"}' | \
  env -i PATH=/usr/bin:/bin HOME="$HOME" "$RES/bin/goat2-host" --speech-worker "$RES/bin/speech-engine")" \
  || { echo "the bundled speech worker failed to run: not installing $APP_NAME" >&2; exit 1; }
[[ "$SPEECH_CHECK" == *'"engine":"transcribe-cpp"'* ]] \
  || { echo "the bundled speech worker did not load transcribe-cpp ($SPEECH_CHECK): not installing $APP_NAME" >&2; exit 1; }
# The bundled goat2 CLI must run and print its usage text.
CLI_CHECK="$(env -i "$RES/bin/goat2" --help 2>&1 || true)"
[[ "$CLI_CHECK" == *"Usage: goat2"* ]] \
  || { echo "the bundled goat2 CLI does not run: not installing $APP_NAME" >&2; exit 1; }
# The update supervisor must run and refuse an unknown argument.
SUPERVISOR_CHECK="$(env -i "$RES/bin/goat2-update-supervisor" --probe)" \
  || { echo "the bundled update supervisor failed to run: not installing $APP_NAME" >&2; exit 1; }
node -e 'const p = JSON.parse(process.argv[1]); if (p.helper !== "goat2-update-supervisor" || p.version !== 1 || p.platform !== "mac_os") process.exit(1)' -- "$SUPERVISOR_CHECK" \
  || { echo "the bundled update supervisor failed probe schema check: not installing $APP_NAME" >&2; exit 1; }
if env -i "$RES/bin/goat2-update-supervisor" --invalid-arg >/dev/null 2>&1; then
  echo "the bundled update supervisor accepted an invalid argument: not installing $APP_NAME" >&2; exit 1
fi
# The bundled macOS passkey helper must run its read-only probe cleanly and fail closed on bad args.
PASSKEY_CHECK="$(env -i "$RES/bin/goat2-passkey-helper" --probe)" \
  || { echo "the bundled passkey helper failed to run: not installing $APP_NAME" >&2; exit 1; }
node -e '
  const p = JSON.parse(process.argv[1]);
  const expectTeam = process.argv[2] !== "" && process.argv[2] !== "not set";
  const ok = p && typeof p === "object" && !Array.isArray(p) && p.status === "ok" && p.version === 1 &&
    p.helper === "goat2-passkey-helper" && p.platform === "mac_os" && p.requiresUserPresence === true &&
    typeof p.supportsAssertion === "boolean" && typeof p.supportsRegistration === "boolean" &&
    (p.unavailableReason === null || typeof p.unavailableReason === "string") &&
    p.checks && typeof p.checks === "object" &&
    p.checks.osSupported === true && p.checks.authenticationServicesAvailable === true &&
    typeof p.checks.signedWithTeam === "boolean" &&
    typeof p.checks.passkeyEntitlementPresent === "boolean" &&
    typeof p.checks.provisioningProfilePresent === "boolean" &&
    (!expectTeam || p.checks.signedWithTeam === true);
  if (!ok) process.exit(1);
' -- "$PASSKEY_CHECK" "${APP_TEAM:-}" \
  || { echo "the bundled passkey helper failed probe schema check: not installing $APP_NAME" >&2; exit 1; }
PASSKEY_BAD_RC=0
PASSKEY_BAD_ARG="$(env -i "$RES/bin/goat2-passkey-helper" --invalid-arg 2>/dev/null)" || PASSKEY_BAD_RC=$?
[[ "$PASSKEY_BAD_RC" -ne 0 ]] \
  || { echo "the bundled passkey helper exited 0 on invalid args: not installing $APP_NAME" >&2; exit 1; }
node -e '
  const p = JSON.parse(process.argv[1]);
  if (!p || typeof p !== "object" || p.status !== "error" || p.version !== 1 || p.error?.code !== "invalid_request") process.exit(1);
' -- "$PASSKEY_BAD_ARG" \
  || { echo "the bundled passkey helper did not fail closed on invalid args: not installing $APP_NAME" >&2; exit 1; }
# Without its endpoint the bridge refuses with this message and exit 2: proof the bundled binary runs.
BRIDGE_CHECK="$(env -i "$RES/bin/goat2-acp-mcp-bridge" </dev/null 2>&1 || true)"
[[ "$BRIDGE_CHECK" == *"requires GOAT_ACP_MCP_ENDPOINT"* ]] \
  || { echo "the bundled goat2-acp-mcp-bridge does not run: not installing $APP_NAME" >&2; exit 1; }
ASIDE_ACP_CHECK="$(env -i "$RES/bin/aside-acp" --version 2>&1 || true)"
[[ "$ASIDE_ACP_CHECK" == "aside-acp "* ]] \
  || { echo "the bundled aside-acp does not run: not installing $APP_NAME" >&2; exit 1; }
# Without a policy the sandbox launcher refuses with its own name in front: proof the signed copy runs.
SANDBOX_CHECK="$(env -i "$RES/bin/goat2-sandbox-exec" 2>&1 || true)"
[[ "$SANDBOX_CHECK" == "goat2-sandbox-exec: "* ]] \
  || { echo "the bundled goat2-sandbox-exec does not run: not installing $APP_NAME" >&2; exit 1; }
# The signed bundle's hc must run and be exactly the pinned version.
HC_CHECK="$(env -i "$RES/bin/hc" --version 2>&1 || true)"
[[ "$HC_CHECK" == "hc $HC_VERSION" ]] \
  || { echo "the bundled hc reports '$HC_CHECK', expected 'hc $HC_VERSION': not installing $APP_NAME" >&2; exit 1; }
# The signed bundle's Pen 2 node must run under both its names and carry this app's version (build-pen-rust.sh stamps it).
for PEN_NAME in ${PEN_BIN:+goat2-pen goat2-pen-rust}; do
  PEN_CHECK="$(env -i "$RES/bin/$PEN_NAME" version 2>&1 || true)"
  [[ "$PEN_CHECK" == "pen $APP_VERSION" ]] \
    || { echo "the bundled $PEN_NAME reports '$PEN_CHECK', expected 'pen $APP_VERSION': not installing $APP_NAME" >&2; exit 1; }
done
# The computer use helper must be the cached build, untouched by the app signing (same bundle id,
# same code directory hash), intact (strict, deep), and carry the pinned driver.
cu_helper_check "$APP" || exit 1
# The screen-cell child must sit beside goat2-host, executable and signed with the bundle.
# shellcheck disable=SC2015 # the message must run when either the file check or the verify fails
[[ -x "$RES/bin/goat2-screen-cell" ]] && codesign --verify --strict "$RES/bin/goat2-screen-cell" \
  || { echo "the bundled goat2-screen-cell is missing or unsigned: not installing $APP_NAME" >&2; exit 1; }
# The bundle must carry no .dSYM or AppleDouble ._* files (AGENTS.md disk & release hygiene).
[[ -z "$(find "$APP" -name '*.dSYM' -print -quit)" ]] \
  || { echo "the app bundle contains a .dSYM: not installing $APP_NAME" >&2; exit 1; }
[[ -z "$(find "$APP" -name '._*' -print -quit)" ]] \
  || { echo "the app bundle contains an AppleDouble ._* file: not installing $APP_NAME" >&2; exit 1; }

if [[ -n "$BUILD_SHA" && -n "$OUT_TAG" ]]; then
  HANDOVER="$HOME/$OUT_ROOT/$OUT_TAG"
  mkdir -p "$HANDOVER"
  ditto "$APP" "$HANDOVER/$APP_NAME.app"
  echo "built: $HANDOVER/$APP_NAME.app"
  exit 0
fi
if [[ $INSTALL == 0 ]]; then
  echo "built: $APP"
  exit 0
fi

install_app "$APP" "$BRANCH $COMMIT$DIRTY_MARK"
prune_devbuild_local
