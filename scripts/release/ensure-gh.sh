#!/usr/bin/env bash
# Sourced helper: make a gh (GitHub CLI) available as "$GH".
#
#   source scripts/release/ensure-gh.sh; ensure_gh; "$GH" release download ...
#
# gh on PATH: GH=gh, nothing is downloaded. Otherwise (e.g. the self-hosted lidge runner, which has no gh) it
# downloads the pinned gh release archive for this OS/arch from the cli/cli GitHub release into a mktemp dir under
# $RUNNER_TEMP (else $TMPDIR, else /tmp), checks its sha256 against the line committed in
# scripts/release/gh-checksums.txt (copied from the release's official gh_<ver>_checksums.txt) and refuses on any
# mismatch or missing line before extracting it. The dir is removed by an EXIT trap this helper sets, so a
# sourcing script must not set its own EXIT trap. Tokens: gh reads GH_TOKEN from the environment as usual.
# Run directly (bash scripts/release/ensure-gh.sh) it does the same and prints the gh version it would use.
# It also defines goat2_extract_zip (below), which scripts/fetch-cua-driver.sh uses for the Windows driver zip.

GH_VERSION="2.106.1"
GOAT2_GH_RELEASE_BASE="https://github.com/cli/cli/releases/download/v$GH_VERSION"
GOAT2_GH_CHECKSUMS="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/gh-checksums.txt"

_goat2_gh_sha256() {
  if command -v shasum >/dev/null; then
    shasum -a 256 "$1"
  else
    sha256sum "$1"
  fi | cut -d' ' -f1
}

# goat2_extract_zip <archive> <dest>: extract a .zip into dest (created if missing, files overwritten).
# Windows GitHub runners' Git Bash has no unzip and its GNU tar cannot read .zip, so it uses the first of:
# unzip; Windows' own bsdtar %SystemRoot%\System32\tar.exe (as scripts/release/fetch-server-runtime.ts does);
# PowerShell Expand-Archive; python3 -m zipfile. The first one found does the work and its status is returned,
# so a bad archive fails instead of falling through. With none of them it fails and names what it tried.
goat2_extract_zip() {
  local archive="$1" dest="$2" win_root win_tar a_win d_win q="'"
  local -a tried=()
  mkdir -p "$dest" || return 1
  if command -v unzip >/dev/null; then
    unzip -oq "$archive" -d "$dest"
    return
  fi
  tried+=("unzip (not on PATH)")
  a_win="$archive"
  d_win="$dest"
  win_root=/c/Windows
  if command -v cygpath >/dev/null; then
    win_root="$(cygpath -u "${SYSTEMROOT:-C:\\Windows}")" || win_root=/c/Windows
    a_win="$(cygpath -w "$archive")" || return 1
    d_win="$(cygpath -w "$dest")" || return 1
  fi
  win_tar="$win_root/System32/tar.exe"
  if [[ -x "$win_tar" ]]; then
    "$win_tar" -xf "$a_win" -C "$d_win"
    return
  fi
  tried+=("Windows bsdtar ($win_tar not found)")
  if command -v powershell.exe >/dev/null; then
    # PowerShell single-quoted strings escape ' as ''.
    powershell.exe -NoProfile -NonInteractive -Command \
      "\$ErrorActionPreference = 'Stop'; Expand-Archive -Force -LiteralPath '${a_win//$q/$q$q}' -DestinationPath '${d_win//$q/$q$q}'"
    return
  fi
  tried+=("powershell.exe (not on PATH)")
  if command -v python3 >/dev/null; then
    python3 -m zipfile -e "$archive" "$dest"
    return
  fi
  tried+=("python3 (not on PATH)")
  echo "goat2_extract_zip: cannot extract $archive: no zip extractor found. Tried:" >&2
  printf '  - %s\n' "${tried[@]}" >&2
  echo "Install unzip (or python3), or on Windows make %SystemRoot%\\System32\\tar.exe or powershell.exe reachable." >&2
  return 1
}

# Prints "<asset> <path of gh inside the extracted archive>" for this machine.
_goat2_gh_asset() {
  local v="$GH_VERSION"
  case "$(uname -s)/$(uname -m)" in
    Linux/x86_64|Linux/amd64) echo "gh_${v}_linux_amd64.tar.gz gh_${v}_linux_amd64/bin/gh" ;;
    Linux/aarch64|Linux/arm64) echo "gh_${v}_linux_arm64.tar.gz gh_${v}_linux_arm64/bin/gh" ;;
    Darwin/x86_64) echo "gh_${v}_macOS_amd64.zip gh_${v}_macOS_amd64/bin/gh" ;;
    Darwin/arm64) echo "gh_${v}_macOS_arm64.zip gh_${v}_macOS_arm64/bin/gh" ;;
    MINGW*/x86_64|MSYS*/x86_64) echo "gh_${v}_windows_amd64.zip bin/gh.exe" ;;
    MINGW*/aarch64|MSYS*/aarch64|MINGW*/arm64|MSYS*/arm64) echo "gh_${v}_windows_arm64.zip bin/gh.exe" ;;
    *) echo "ensure-gh: no pinned gh archive for $(uname -s)/$(uname -m)" >&2; return 1 ;;
  esac
}

# _goat2_gh_can_verify_bundles <gh>: its "attestation verify" takes the flags scripts/fetch-cua-driver.sh passes
# (--bundle, --source-digest, --source-ref, --signer-workflow). Older installs (Ubuntu's 2.45) have no attestation
# command at all; one without --source-ref is passed over too, so the tag check is never silently dropped.
_goat2_gh_can_verify_bundles() {
  local help
  help="$("$1" attestation verify --help 2>/dev/null)" || return 1
  [[ "$help" == *--bundle* && "$help" == *--source-digest* && "$help" == *--source-ref* \
    && "$help" == *--signer-workflow* ]]
}

# ensure_gh [--attestation]: with --attestation a gh on PATH is used only if it can verify a Sigstore bundle
# offline; otherwise the pinned gh is downloaded as when none is installed.
ensure_gh() {
  if command -v gh >/dev/null; then
    if [[ "${1:-}" != --attestation ]] || _goat2_gh_can_verify_bundles gh; then
      GH=gh
      return 0
    fi
    echo "ensure-gh: gh on PATH cannot run 'attestation verify --bundle', using the pinned gh instead" >&2
  fi
  local spec asset inner want got base reported
  spec="$(_goat2_gh_asset)" || return 1
  asset="${spec%% *}"
  inner="${spec#* }"
  want="$(awk -v a="$asset" '$1 !~ /^#/ && $2 == a { print $1 }' "$GOAT2_GH_CHECKSUMS")"
  if [[ ! "$want" =~ ^[0-9a-f]{64}$ ]]; then
    echo "ensure-gh: $GOAT2_GH_CHECKSUMS has no single sha256 for $asset" >&2
    return 1
  fi
  command -v curl >/dev/null || { echo "ensure-gh: gh is not on PATH and curl is missing" >&2; return 1; }
  base="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
  if command -v cygpath >/dev/null; then base="$(cygpath -u "$base")"; fi
  GOAT2_GH_TMP="$(mktemp -d "$base/goat2-gh.XXXXXX")" || return 1
  # shellcheck disable=SC2064 # expand the path now: the dir to remove is fixed
  trap "rm -rf '$GOAT2_GH_TMP'" EXIT
  echo "ensure-gh: downloading pinned gh $GH_VERSION ($asset)" >&2
  curl -fsSL --proto '=https' --tlsv1.2 --retry 3 -o "$GOAT2_GH_TMP/$asset" "$GOAT2_GH_RELEASE_BASE/$asset" || {
    echo "ensure-gh: download of $asset failed" >&2; return 1; }
  got="$(_goat2_gh_sha256 "$GOAT2_GH_TMP/$asset")"
  if [[ "$got" != "$want" ]]; then
    echo "ensure-gh: $asset is $got, pinned $want (scripts/release/gh-checksums.txt); refusing it" >&2
    rm -f "$GOAT2_GH_TMP/$asset"
    return 1
  fi
  mkdir "$GOAT2_GH_TMP/x"
  case "$asset" in
    *.zip) goat2_extract_zip "$GOAT2_GH_TMP/$asset" "$GOAT2_GH_TMP/x" || return 1 ;;
    *) tar xzf "$GOAT2_GH_TMP/$asset" -C "$GOAT2_GH_TMP/x" || return 1 ;;
  esac
  GH="$GOAT2_GH_TMP/x/$inner"
  [[ -x "$GH" ]] || { echo "ensure-gh: $asset has no executable $inner" >&2; return 1; }
  reported="$("$GH" --version | awk 'NR == 1 { print $3 }')"
  [[ "$reported" == "$GH_VERSION" ]] || {
    echo "ensure-gh: downloaded gh reports $reported, pinned $GH_VERSION" >&2; return 1; }
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  set -euo pipefail
  ensure_gh
  echo "ensure-gh: using $GH ($("$GH" --version | head -n1))"
fi
