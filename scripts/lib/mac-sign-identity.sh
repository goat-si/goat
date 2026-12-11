#!/usr/bin/env bash
# Signing identity choice for macOS GOAT 2 builds, shared by scripts/build-computer-use-helper.sh and
# scripts/build-dev-app.sh (sourced, never run). Pure text functions over "security find-identity -v -p
# codesigning" output, so tests feed them fixtures on any OS.
#
# Dev builds take any maintainer's certificate: a valid "Developer ID Application" identity first, then
# "Apple Development" (or its older name "Mac Developer"). Within a kind the choice is deterministic
# (sorted by name, then SHA-1). Nightly and Stable take only the Developer ID Application identity of the
# team goat2-host pins for release bundles (GOAT_DEVELOPER_ID_TEAM in
# crates/goat2-host-cua/src/cua/permissions/signature.rs, read by goat_mac_release_team).
#
# A pick sets GOAT_SIGN_SHA1 (sign with this: unambiguous even when two certificates share a name),
# GOAT_SIGN_NAME, GOAT_SIGN_KIND (developer-id | apple-development | other) and GOAT_SIGN_CHOICES (how many
# distinct names the chosen kind offered).
# shellcheck disable=SC2034 # the GOAT_SIGN_* results are read by the scripts that source this file

# goat_mac_sign_list: stdin "security find-identity" output; stdout "<SHA1>|<name>" per valid identity,
# SHA-1 upper-cased, sorted by name then SHA-1, duplicates dropped.
goat_mac_sign_list() {
  awk '
    match($0, /^[[:space:]]*[0-9]+\)[[:space:]]+[0-9A-Fa-f]+[[:space:]]+"/) {
      rest = $0
      sub(/^[[:space:]]*[0-9]+\)[[:space:]]+/, "", rest)
      hash = rest
      sub(/[[:space:]].*$/, "", hash)
      if (length(hash) != 40) next
      hash = toupper(hash)
      name = substr(rest, 41)
      sub(/^[[:space:]]+"/, "", name)
      if (name !~ /"$/) next
      sub(/"$/, "", name)
      if (name == "" || name ~ /\|/) next
      print name "|" hash
    }
  ' | LC_ALL=C sort -u | awk -F'|' '{ print $2 "|" $1 }'
}

# goat_mac_sign_kind <name>: developer-id, apple-development or other.
goat_mac_sign_kind() {
  case "$1" in
    "Developer ID Application: "*) echo developer-id ;;
    "Apple Development: "* | "Mac Developer: "*) echo apple-development ;;
    *) echo other ;;
  esac
}

goat_mac_sign_reset() {
  GOAT_SIGN_SHA1=""
  GOAT_SIGN_NAME=""
  GOAT_SIGN_KIND=""
  GOAT_SIGN_CHOICES=0
}

# goat_mac_sign_set <SHA1|name line> <choices>
goat_mac_sign_set() {
  GOAT_SIGN_SHA1="${1%%|*}"
  GOAT_SIGN_NAME="${1#*|}"
  GOAT_SIGN_KIND="$(goat_mac_sign_kind "$GOAT_SIGN_NAME")"
  GOAT_SIGN_CHOICES="$2"
}

# goat_mac_sign_pick_dev <find-identity output>: the Dev pick. Returns 1 when no usable identity exists.
goat_mac_sign_pick_dev() {
  local list kind lines first line
  goat_mac_sign_reset
  list="$(printf '%s\n' "$1" | goat_mac_sign_list)"
  for kind in developer-id apple-development; do
    lines=""
    while IFS= read -r line; do
      [[ -n "$line" && "$(goat_mac_sign_kind "${line#*|}")" == "$kind" ]] && lines+="$line"$'\n'
    done <<<"$list"
    [[ -n "$lines" ]] || continue
    first="$(printf '%s' "$lines" | head -n 1)"
    goat_mac_sign_set "$first" "$(printf '%s' "$lines" | cut -d'|' -f2- | LC_ALL=C sort -u | grep -c .)"
    return 0
  done
  return 1
}

# goat_mac_sign_pick_release <find-identity output> <team>: the Developer ID Application identity of <team>
# (first in sort order). Returns 1 when there is none.
goat_mac_sign_pick_release() {
  local team="$2" line found=""
  goat_mac_sign_reset
  [[ "$team" =~ ^[A-Z0-9]{10}$ ]] || return 1
  while IFS= read -r line; do
    case "${line#*|}" in "Developer ID Application: "*" ($team)") found="$line"; break ;; esac
  done < <(printf '%s\n' "$1" | goat_mac_sign_list)
  [[ -n "$found" ]] || return 1
  goat_mac_sign_set "$found" 1
}

# goat_mac_sign_match <find-identity output> <name or SHA-1>: an explicitly named identity. Returns 1 when
# none matches. A name shared by several certificates resolves to the first SHA-1 in sort order.
goat_mac_sign_match() {
  local want="$2" want_upper line found=""
  goat_mac_sign_reset
  want_upper="$(printf '%s' "$want" | tr '[:lower:]' '[:upper:]')"
  while IFS= read -r line; do
    [[ -n "$line" ]] || continue
    if [[ "${line#*|}" == "$want" || "${line%%|*}" == "$want_upper" ]]; then found="$line"; break; fi
  done < <(printf '%s\n' "$1" | goat_mac_sign_list)
  [[ -n "$found" ]] || return 1
  goat_mac_sign_set "$found" 1
}

# goat_mac_release_team <repo>: the Developer ID team goat2-host pins for Nightly and Stable bundles.
goat_mac_release_team() {
  local team
  team="$(sed -n 's/^pub const GOAT_DEVELOPER_ID_TEAM: &str = "\([A-Z0-9]\{10\}\)";$/\1/p' \
    "$1/crates/goat2-host-cua/src/cua/permissions/signature.rs" 2>/dev/null | head -n 1)"
  [[ -n "$team" ]] || return 1
  printf '%s\n' "$team"
}

# goat_mac_dev_requirement <bundle id> <team>: the designated requirement of a team-signed Dev bundle. macOS
# privacy settings (TCC) keep one entry for every build that satisfies it, whatever its code hash, and
# goat2-host checks the same text with codesign -R=. The certificate kind is left out on purpose: moving
# between Apple Development and Developer ID within one team keeps the entry.
goat_mac_dev_requirement() {
  printf 'identifier "%s" and anchor apple generic and certificate leaf[subject.OU] = "%s"\n' "$1" "$2"
}

# goat_mac_release_requirement <bundle id> <team>: the Developer ID designated requirement of Nightly and
# Stable bundles (Developer ID intermediate and Developer ID Application leaf).
goat_mac_release_requirement() {
  printf 'identifier "%s" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = "%s"\n' "$1" "$2"
}

# goat_mac_requirement_text <requirement>: comparable form of a requirement. codesign -d -r- prints back what it
# stored in its own text: its own spacing, quotes only where a value needs them (a plain team ID has none), and the
# "exists" match written as the comment "/* exists */". Quotes and whitespace go, and that one comment becomes exists.
goat_mac_requirement_text() {
  local text
  text="$(tr -d '" \t\n' <<<"$1")"
  printf '%s\n' "${text//\/\*exists\*\//exists}"
}

# goat_mac_requirement_same <embedded> <wanted>: true when codesign -d -r- printed back the requirement we asked for.
goat_mac_requirement_same() {
  [[ "$(goat_mac_requirement_text "$1")" == "$(goat_mac_requirement_text "$2")" ]]
}

# goat_mac_adhoc_note <app name>: the one line every ad-hoc Dev build prints.
goat_mac_adhoc_note() {
  echo "note: $1 is signed ad-hoc: macOS ties its Accessibility and Screen Recording grants to each build's code hash, so every rebuild asks again and adds another privacy entry; add an Apple Development or Developer ID Application certificate to the login keychain (or set GOAT2_CUA_SIGN_IDENTITY) to keep one entry (docs/operations/computer-use-dev.md)." >&2
}

