#!/usr/bin/env bash
# Checks that this Mac can sign and notarize GOAT 2 release builds, the way the
# goat2 release workflows use it. Lifted from v1 scripts/goat-mac-runner/preflight.sh.
# Prints no secret values, process command lines, or environment dumps.
#
#   bash scripts/release/mac-runner-preflight.sh            # human checklist
#   bash scripts/release/mac-runner-preflight.sh --ci       # export signing env to $GITHUB_ENV
#   bash scripts/release/mac-runner-preflight.sh --offline  # skip the notary service check
#   bash scripts/release/mac-runner-preflight.sh --signing  # fast Developer ID check before a local build
#
# Options: --team <id> (default U9ATA49N28), --profile <name> (default goat-notary).
#
# --signing checks only what a Developer ID build needs before it starts compiling, in seconds: macOS, the
# login keychain unlocked, the Developer ID Application identity, one real codesign of a scratch binary
# (30 s limit) and gh on PATH (scripts/fetch-cua-driver.sh). scripts/build-dev-app.sh and
# scripts/build-computer-use-helper.sh run it, because SSH sessions cannot use the login keychain and
# would otherwise fail with errSecInternalComponent minutes into the build.
#   --identity <name|SHA-1>  probe this identity instead of the team's single Developer ID Application one
#   --any-team               with --identity: accept an identity of another team (Dev builds)
set -uo pipefail

team="U9ATA49N28"
profile="goat-notary"
ci=false
offline=false
signing=false
want_identity=""
any_team=false
while [ "$#" -gt 0 ]; do
  case "$1" in
    --ci) ci=true ;;
    --offline) offline=true ;;
    --signing) signing=true ;;
    --any-team) any_team=true ;;
    --identity)
      if [ "$#" -lt 2 ] || [ -z "$2" ]; then echo "preflight: --identity requires a value" >&2; exit 2; fi
      want_identity="$2"
      shift
      ;;
    --team)
      if [ "$#" -lt 2 ]; then echo "preflight: --team requires a value" >&2; exit 2; fi
      team="$2"
      shift
      ;;
    --profile)
      if [ "$#" -lt 2 ]; then echo "preflight: --profile requires a value" >&2; exit 2; fi
      profile="$2"
      shift
      ;;
    *) echo "preflight: unknown option $1" >&2; exit 2 ;;
  esac
  shift
done

if ! printf '%s' "$team" | grep -E '^[A-Z0-9]{10}$' >/dev/null; then
  echo "preflight: invalid --team '$team' (expected 10 uppercase alphanumeric characters)" >&2
  exit 2
fi
if [ -z "$profile" ] || ! printf '%s' "$profile" | grep -E '^[A-Za-z0-9._-]+$' >/dev/null; then
  echo "preflight: invalid --profile '$profile'" >&2
  exit 2
fi
if [ -n "$want_identity" ] && [ "$signing" = false ]; then
  echo "preflight: --identity is a --signing option" >&2
  exit 2
fi
if [ "$signing" = true ] && [ "$ci" = true ]; then
  echo "preflight: --signing and --ci do not combine" >&2
  exit 2
fi

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
keychain="$HOME/Library/Keychains/login.keychain-db"

# --signing checks the caller's own PATH: the build that calls it runs gh (fetch-cua-driver.sh) with that PATH,
# not with the folders added below.
caller_tools=""
for tool in security codesign gh; do
  if command -v "$tool" >/dev/null 2>&1; then caller_tools="$caller_tools $tool"; fi
done

# The runner LaunchAgent keeps the PATH it was configured with; prepend standard
# user/Homebrew/kache/vite-plus tool directories so cargo, node, pnpm, and gh are found.
for extra_dir in \
  "$HOME/.local/lib/kache/shims" \
  "$HOME/.cargo/bin" \
  "$HOME/.vite-plus/bin" \
  "$HOME/.local/bin" \
  "/opt/homebrew/bin"; do
  if [ -d "$extra_dir" ]; then
    case ":$PATH:" in
      *":$extra_dir:"*) ;;
      *) PATH="$extra_dir:$PATH" ;;
    esac
  fi
done

failures=0
pass() { printf '  ok    %s\n' "$1"; }
fail() { printf '  FAIL  %s\n        %s\n' "$1" "$2"; failures=$((failures + 1)); }

scratch=""
cleanup() {
  if [ -n "$scratch" ] && [ -d "$scratch" ]; then
    rm -rf "$scratch"
  fi
}
trap cleanup EXIT

# Runs a command with a time limit (macOS has no timeout(1)); returns 124 on expiry.
with_timeout() {
  local seconds="$1"; shift
  "$@" &
  local pid=$!
  ( sleep "$seconds"; kill -TERM "$pid" 2>/dev/null ) &
  local watchdog=$!
  wait "$pid"
  local status=$?
  if kill -0 "$watchdog" 2>/dev/null; then
    kill "$watchdog" 2>/dev/null
    wait "$watchdog" 2>/dev/null
    return "$status"
  fi
  wait "$watchdog" 2>/dev/null || true
  return 124
}

if [ "$signing" = true ]; then
  echo "GOAT 2 Developer ID signing preflight on $(hostname -s 2>/dev/null || hostname) (${want_identity:-team $team})"
else
  echo "GOAT 2 release runner preflight (team $team, notary profile $profile)"
fi

# 1. OS & GUI login session (login keychain requires the logged-in Aqua session).
os_name="$(uname -s 2>/dev/null || echo unknown)"
if [ "$os_name" = "Darwin" ]; then
  pass "running on macOS (Darwin)"
  macos_version="$(sw_vers -productVersion 2>/dev/null || echo unknown)"
  sdk_version="$(xcrun --show-sdk-version 2>/dev/null || echo unknown)"
  printf '  info  macOS %s (SDK %s)\n' "$macos_version" "$sdk_version"
else
  fail "running on '$os_name'" "macOS (Darwin) is required for GOAT 2 Mac release signing and notarization."
fi

session="$(launchctl managername 2>/dev/null || echo unknown)"
if [ "$session" = "Aqua" ]; then
  pass "running in the Aqua (GUI login) session"
elif [ "$signing" = true ]; then
  # A build may still sign from another session once the keychain is unlocked; the codesign probe decides.
  printf '  info  running in the %s session; SSH and LaunchDaemon sessions usually cannot use the login keychain\n' "$session"
else
  fail "running in the '$session' session" \
    "Run the runner as a LaunchAgent of the logged-in user (svc.sh install); SSH and LaunchDaemon sessions cannot use the login keychain."
fi

if [ "$signing" = true ]; then
  # 2s. The tools a Developer ID build calls; gh fetches and proves the cua-driver (scripts/fetch-cua-driver.sh).
  for tool in security codesign gh; do
    if [[ " $caller_tools " == *" $tool "* ]]; then
      pass "$tool"
    else
      fail "$tool is not on the build's PATH" "Install $tool or add its folder (Homebrew: /opt/homebrew/bin) to PATH."
    fi
  done
else
  # 2. Apple signing/packaging and build tools.
  for tool in codesign spctl hdiutil ditto security node pnpm gh; do
    if command -v "$tool" >/dev/null 2>&1; then
      pass "$tool"
    else
      fail "$tool" "Install $tool and ensure it is on the runner user's PATH."
    fi
  done
  for tool in notarytool stapler; do
    if xcrun --find "$tool" >/dev/null 2>&1; then
      pass "xcrun $tool"
    else
      fail "xcrun $tool" "Install the Xcode Command Line Tools (xcode-select --install)."
    fi
  done

  # 3. Rust toolchain (cargo + aarch64-apple-darwin target).
  if command -v cargo >/dev/null 2>&1 && command -v rustup >/dev/null 2>&1; then
    installed="$(rustup target list --installed 2>/dev/null || true)"
    if printf '%s\n' "$installed" | grep -x "aarch64-apple-darwin" >/dev/null; then
      pass "rust toolchain (cargo + aarch64-apple-darwin)"
    else
      fail "rust target aarch64-apple-darwin" "Run: rustup target add aarch64-apple-darwin"
    fi
  else
    fail "rust toolchain" "Install rustup (https://rustup.rs) for the runner user with target aarch64-apple-darwin."
  fi

  # 4. Disk and machine hygiene preflight (AGENTS.md section 4 & 7).
  if [ -x "$repo_root/scripts/disk-preflight.sh" ]; then
    if "$repo_root/scripts/disk-preflight.sh" >/dev/null 2>&1; then
      pass "scripts/disk-preflight.sh"
    else
      fail "scripts/disk-preflight.sh refused" "Check free disk space (>= 40 GB) and kache status on this runner."
    fi
  else
    fail "scripts/disk-preflight.sh missing" "Expected executable script at $repo_root/scripts/disk-preflight.sh."
  fi
fi

# 5. Keychain unlocked.
if security show-keychain-info "$keychain" >/dev/null 2>&1; then
  pass "login keychain is unlocked"
else
  fail "login keychain is locked or unreachable" \
    "Run from the logged-in GUI session of this Mac or log in at its console; SSH sessions cannot use the login keychain."
fi

# 6. Signing identity: exactly one valid Developer ID Application identity for the team, or with --identity
# exactly one valid codesigning identity of that name or SHA-1 (of the team unless --any-team).
if [ -n "$want_identity" ]; then
  want_upper="$(printf '%s' "$want_identity" | tr '[:lower:]' '[:upper:]')"
  identities="$(security find-identity -v -p codesigning "$keychain" 2>/dev/null |
    sed -n 's/^ *[0-9]*) \([0-9A-Fa-f]\{40\}\) "\(.*\)"$/\1 \2/p' | sort -u |
    while IFS= read -r line; do
      hash="$(printf '%s' "${line%% *}" | tr '[:lower:]' '[:upper:]')"
      if [ "${line#* }" = "$want_identity" ] || [ "$hash" = "$want_upper" ]; then printf '%s\n' "$hash ${line#* }"; fi
    done)"
else
  identities="$(security find-identity -v -p codesigning "$keychain" 2>/dev/null |
    sed -n "s/^ *[0-9]*) \([0-9A-F]\{40\}\) \"\(Developer ID Application: .* ($team)\)\"$/\1 \2/p" | sort -u)"
fi
count="$(printf '%s' "$identities" | grep -c . || true)"
identity_hash=""
identity_name=""
if [ "$count" = "1" ] && [ -n "$want_identity" ] && [ "$any_team" = false ] &&
  { [ "${identities%" ($team)"}" = "$identities" ] || [ "${identities#* Developer ID Application: }" = "$identities" ]; }; then
  fail "signing identity '$want_identity' is not a Developer ID Application identity of team $team" \
    "Use the Developer ID Application identity of team $team (or omit the identity to pick it automatically)."
elif [ "$count" = "1" ]; then
  identity_hash="${identities%% *}"
  identity_name="${identities#* }"
  pass "signing identity: $identity_name"
elif [ "$count" = "0" ] && [ -n "$want_identity" ]; then
  fail "signing identity '$want_identity' is not a valid codesigning identity in the login keychain" \
    "Check the name or SHA-1 with: security find-identity -v -p codesigning"
elif [ "$count" = "0" ]; then
  fail "no Developer ID Application identity for team $team in the login keychain" \
    "Import the Developer ID Application certificate and private key into the login keychain."
elif [ -n "$want_identity" ]; then
  fail "$count codesigning identities match '$want_identity'" \
    "Name the identity by its SHA-1 (security find-identity -v -p codesigning) or remove the duplicates."
else
  fail "$count Developer ID Application identities for team $team" \
    "Keep exactly one valid Developer ID Application identity for team $team in the login keychain."
fi

# 7. Unattended codesign probe (60s timeout; 30s with --signing).
probe_seconds=60
[ "$signing" = true ] && probe_seconds=30
if [ -n "$identity_hash" ]; then
  scratch="$(mktemp -d)"
  cp /usr/bin/true "$scratch/goat2-preflight"
  if with_timeout "$probe_seconds" codesign --force --sign "$identity_hash" --keychain "$keychain" --options runtime --timestamp "$scratch/goat2-preflight" >/dev/null 2>&1 &&
    codesign --verify --strict "$scratch/goat2-preflight" >/dev/null 2>&1; then
    pass "codesign can use the private key unattended"
  else
    fail "codesign could not sign a scratch binary (${probe_seconds}s limit)" \
      "Unlock the login keychain from the logged-in GUI session and allow codesign to use the key without a dialog (Always Allow or partition list)."
  fi
  rm -rf "$scratch"
  scratch=""
fi

# 8. Notary credentials check (90s timeout unless --offline).
if [ "$signing" = true ]; then
  :
elif [ "$offline" = true ]; then
  echo "  skip  notarytool profile check (--offline)"
elif with_timeout 90 xcrun notarytool history --keychain-profile "$profile" --keychain "$keychain" >/dev/null 2>&1; then
  pass "notarytool profile '$profile' authenticates"
else
  fail "notarytool profile '$profile' did not authenticate" \
    "Store credentials once: xcrun notarytool store-credentials $profile --apple-id <Apple ID> --team-id $team"
fi

if [ "$failures" -gt 0 ]; then
  echo "preflight: $failures check(s) failed"
  exit 1
fi

if [ "$ci" = true ]; then
  if [ -z "${GITHUB_ENV:-}" ]; then
    echo "preflight: --ci needs GITHUB_ENV" >&2
    exit 1
  fi
  {
    printf 'GOAT2_MAC_SIGN_IDENTITY=%s\n' "$identity_name"
    printf 'APPLE_KEYCHAIN=%s\n' "$keychain"
    printf 'APPLE_KEYCHAIN_PROFILE=%s\n' "$profile"
    printf 'GOAT_APPLE_TEAM_ID=%s\n' "$team"
  } >> "$GITHUB_ENV"
  if [ -n "${GITHUB_PATH:-}" ]; then
    for extra_dir in \
      "$HOME/.local/lib/kache/shims" \
      "$HOME/.cargo/bin" \
      "$HOME/.vite-plus/bin" \
      "$HOME/.local/bin" \
      "/opt/homebrew/bin"; do
      if [ -d "$extra_dir" ]; then
        printf '%s\n' "$extra_dir" >> "$GITHUB_PATH"
      fi
    done
  fi
fi

echo "preflight: ready"
