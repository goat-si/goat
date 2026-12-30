#!/usr/bin/env bash
# Installs the iOS certificate and provisioning profile for one release job on mac-studio, and takes them away again
# (mobile-ios-release.yml). mac-studio keeps its disk and its user keychains between jobs.
#
#   ios-release-signing.sh install   needs the IOS_* secrets and GITHUB_RUN_ID, writes IOS_SIGNING_KEYCHAIN to $GITHUB_ENV
#   ios-release-signing.sh cleanup   needs no secrets and is safe to repeat
#
# install starts with cleanup, so what a crashed or killed job left behind goes at the next start.
set -euo pipefail

: "${RUNNER_TEMP:?}" "${HOME:?}"
keychain_name=goat2-ios-release.keychain-db
keychain="$RUNNER_TEMP/$keychain_name"
certificate="$RUNNER_TEMP/goat2-ios-release.p12"
profiles="$HOME/Library/MobileDevice/Provisioning Profiles"

# The user's keychain search list without ours, in others. xcodebuild finds identities only through this list.
others=()
read_search_list() {
  local listed entry
  others=()
  listed="$(security list-keychains -d user)"
  while IFS= read -r entry; do
    entry="${entry#*\"}"
    entry="${entry%\"*}"
    case "$entry" in ""|*/"$keychain_name") ;; *) others+=("$entry") ;; esac
  done <<< "$listed"
  [ "${#others[@]}" -gt 0 ] || others=("$HOME/Library/Keychains/login.keychain-db")
}

# One argument of a command for "security -i", which reads commands from stdin: a password in argv shows in process lists.
quoted() {
  local value="${1//\\/\\\\}"
  printf '"%s"' "${value//\"/\\\"}"
}

cleanup() {
  rm -rf "$certificate" "$RUNNER_TEMP/private_keys" "$RUNNER_TEMP/export-options.plist" "$profiles"/goat2-release-*.mobileprovision
  read_search_list
  security list-keychains -d user -s "${others[@]}"
  security delete-keychain "$keychain" 2>/dev/null || true
  rm -f "$keychain"
}

install() {
  : "${IOS_SIGNING_CERTIFICATE_P12_B64:?}" "${IOS_SIGNING_CERTIFICATE_PASSWORD:?}" "${IOS_SIGNING_KEYCHAIN_PASSWORD:?}"
  : "${IOS_PROVISIONING_PROFILE_B64:?}" "${GITHUB_RUN_ID:?}" "${GITHUB_ENV:?}"
  umask 077
  cleanup
  trap '[ "$?" -eq 0 ] || cleanup' EXIT
  local password path
  password="$(quoted "$IOS_SIGNING_KEYCHAIN_PASSWORD")"
  path="$(quoted "$keychain")"
  printf 'create-keychain -p %s %s\n' "$password" "$path" | security -i > /dev/null
  security set-keychain-settings -lut 21600 "$keychain"
  printf 'unlock-keychain -p %s %s\n' "$password" "$path" | security -i > /dev/null
  printf '%s' "$IOS_SIGNING_CERTIFICATE_P12_B64" | base64 --decode > "$certificate"
  printf 'import %s -k %s -P %s -T /usr/bin/codesign -T /usr/bin/security\n' \
    "$(quoted "$certificate")" "$path" "$(quoted "$IOS_SIGNING_CERTIFICATE_PASSWORD")" | security -i > /dev/null
  rm -f "$certificate"
  # Without the partition list codesign asks for permission in a dialog nobody answers.
  printf 'set-key-partition-list -S apple-tool:,apple:,codesign: -s -k %s %s\n' "$password" "$path" | security -i > /dev/null
  security list-keychains -d user -s "$keychain" "${others[@]}"
  mkdir -p "$profiles"
  printf '%s' "$IOS_PROVISIONING_PROFILE_B64" | base64 --decode > "$profiles/goat2-release-$GITHUB_RUN_ID.mobileprovision"
  printf 'IOS_SIGNING_KEYCHAIN=%s\n' "$keychain" >> "$GITHUB_ENV"
}

case "${1:-}" in
  install) install ;;
  cleanup) cleanup ;;
  *) echo "usage: ios-release-signing.sh install|cleanup" >&2; exit 2 ;;
esac
