#!/usr/bin/env bash
# Tests the maintainer-portable signing choice for macOS Dev builds (scripts/lib/mac-sign-identity.sh) and
# scripts/build-computer-use-helper.sh --dry-run: identity auto-selection, explicit identities, the Dev-only ad-hoc
# fallback, release channels pinned to the release team, and the local cua-driver hot-swap checks. Runs on any OS with
# fake uname, security, file and lipo on PATH; never signs or builds. docs/operations/computer-use-dev.md.
#
# usage: scripts/test-mac-sign-identity.sh
# shellcheck disable=SC2015 # "cond && ok ... || fail ...": ok only echoes, so fail runs exactly when cond is false
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
unset GOAT2_MAC_SIGN_IDENTITY GOAT2_CUA_SIGN_IDENTITY GOAT2_LOCAL_CUA_DRIVER GOAT2_HELPER_ARCH \
  GOAT2_HELPER_SIGNING_CHECK_ONLY
# shellcheck source-path=SCRIPTDIR source=lib/mac-sign-identity.sh
source "$ROOT/scripts/lib/mac-sign-identity.sh"

FAILS=0
fail() { echo "FAIL: $*"; FAILS=$((FAILS + 1)); }
ok() { echo "ok: $*"; }
expect() { [[ "$2" == "$3" ]] && ok "$1" || fail "$1: got '$2', want '$3'"; }

RELEASE_TEAM="$(goat_mac_release_team "$ROOT")"
[[ "$RELEASE_TEAM" =~ ^[A-Z0-9]{10}$ ]] && ok "release team read from signature.rs" || fail "release team: '$RELEASE_TEAM'"

H1=1111111111111111111111111111111111111111
H2=2222222222222222222222222222222222222222
H3=3333333333333333333333333333333333333333
H4=4444444444444444444444444444444444444444
H5=5555555555555555555555555555555555555555
row() { printf '  %s) %s "%s"\n' "$1" "$2" "$3"; }
APPLEDEV="$(row 1 "$H1" "Apple Development: Maintainer One (PERSON0001)")"
DEVID_B="$(row 2 "$H2" "Developer ID Application: Beta Org (BETA000002)")"
DEVID_A="$(row 3 "$H3" "Developer ID Application: Alpha Org (ALPHA00001)")"
DISTRIB="$(row 4 "$H4" "Apple Distribution: Alpha Org (ALPHA00001)")"
RELEASE="$(row 5 "$H5" "Developer ID Application: Release Org ($RELEASE_TEAM)")"
FOOTER="     N valid identities found"
NL=$'\n'

echo "==> picking an identity (scripts/lib/mac-sign-identity.sh)"
goat_mac_sign_pick_dev "$APPLEDEV$NL$DEVID_B$NL$DEVID_A$NL$DISTRIB$NL$FOOTER"
expect "Developer ID Application wins over Apple Development, first by name" "$GOAT_SIGN_SHA1" "$H3"
expect "kind" "$GOAT_SIGN_KIND" developer-id
expect "two Developer ID names counted (the build prints a pin hint)" "$GOAT_SIGN_CHOICES" 2
goat_mac_sign_pick_dev "$DISTRIB$NL$APPLEDEV"
expect "Apple Development when no Developer ID; distribution certificates never" "$GOAT_SIGN_SHA1" "$H1"
expect "Apple Development kind" "$GOAT_SIGN_KIND" apple-development
goat_mac_sign_pick_dev "$(row 1 "$H2" "Mac Developer: Legacy Name (LEGACY0001)")"
expect "the older Mac Developer name counts as Apple Development" "$GOAT_SIGN_KIND" apple-development
goat_mac_sign_pick_dev "$DISTRIB$NL     0 valid identities found" && fail "distribution-only keychain picked" \
  || ok "no usable identity: nothing picked (ad-hoc)"
SAME_1="$(row 1 "$H2" "Developer ID Application: Same (SAME000001)")"
SAME_2="$(row 2 "$H1" "Developer ID Application: Same (SAME000001)")"
goat_mac_sign_pick_dev "$SAME_1$NL$SAME_2"
expect "one name on two certificates: signed by the first SHA-1, never by the ambiguous name" "$GOAT_SIGN_SHA1" "$H1"
goat_mac_sign_pick_dev "$(row 1 "$H2" "Developer ID Application: Pipe|Name (PIPE000001)")" \
  && fail "a name with | was picked" || ok "a name the list format cannot carry is skipped"
goat_mac_sign_pick_release "$DEVID_A$NL$RELEASE$NL$APPLEDEV" "$RELEASE_TEAM"
expect "release pick: only the release team's Developer ID" "$GOAT_SIGN_SHA1" "$H5"
goat_mac_sign_pick_release "$DEVID_A$NL$APPLEDEV" "$RELEASE_TEAM" && fail "release picked another team" \
  || ok "release pick refuses other teams"
goat_mac_sign_match "$APPLEDEV$NL$DEVID_A" "$(tr '[:upper:]' '[:lower:]' <<<"$H3")"
expect "explicit identity by lower-case SHA-1" "$GOAT_SIGN_NAME" "Developer ID Application: Alpha Org (ALPHA00001)"
goat_mac_sign_match "$APPLEDEV" "Apple Development: Maintainer One (PERSON0001)"
expect "explicit identity by name" "$GOAT_SIGN_SHA1" "$H1"
goat_mac_sign_match "$APPLEDEV" "Nobody" && fail "unknown identity matched" || ok "unknown explicit identity: no match"
expect "Dev designated requirement: bundle id and team only" \
  "$(goat_mac_dev_requirement si.goat.goat2.dev.computer-use ALPHA00001)" \
  'identifier "si.goat.goat2.dev.computer-use" and anchor apple generic and certificate leaf[subject.OU] = "ALPHA00001"'

echo "==> comparing an embedded designated requirement with the wanted one (goat_mac_requirement_same)"
# What codesign -d -r- prints after signing with these requirements (captured on macOS with a Developer ID
# Application certificate): quotes dropped around a plain team ID, and each "exists" written as "/* exists */".
NIGHTLY_ID=si.goat.goat2.nightly.computer-use
APPLE_RELEASE_DR="identifier \"$NIGHTLY_ID\" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] /* exists */ and certificate leaf[field.1.2.840.113635.100.6.1.13] /* exists */ and certificate leaf[subject.OU] = U9ATA49N28"
APPLE_DEV_DR='identifier "si.goat.goat2.dev.computer-use" and anchor apple generic and certificate leaf[subject.OU] = U9ATA49N28'
goat_mac_requirement_same "$APPLE_RELEASE_DR" "$(goat_mac_release_requirement "$NIGHTLY_ID" U9ATA49N28)" \
  && ok "release requirement matches codesign's printout with /* exists */" \
  || fail "release requirement does not match codesign's printout with /* exists */"
goat_mac_requirement_same "$APPLE_DEV_DR" "$(goat_mac_dev_requirement si.goat.goat2.dev.computer-use U9ATA49N28)" \
  && ok "Dev requirement matches codesign's printout" || fail "Dev requirement does not match codesign's printout"
goat_mac_requirement_same "$APPLE_RELEASE_DR" "$(goat_mac_release_requirement "$NIGHTLY_ID" ALPHA00001)" \
  && fail "another team's release requirement matched" || ok "another team's release requirement does not match"
goat_mac_requirement_same "$APPLE_RELEASE_DR" "$(goat_mac_dev_requirement "$NIGHTLY_ID" U9ATA49N28)" \
  && fail "a requirement without the Developer ID certificate checks matched" \
  || ok "a requirement without the Developer ID certificate checks does not match"
goat_mac_requirement_same "${APPLE_RELEASE_DR//\/\* exists \*\//}" "$(goat_mac_release_requirement "$NIGHTLY_ID" U9ATA49N28)" \
  && fail "a printout without the exists checks matched" || ok "a printout without the exists checks does not match"
goat_mac_requirement_same "${APPLE_RELEASE_DR/\/\* exists \*\//\/\* absent \*\/}" \
  "$(goat_mac_release_requirement "$NIGHTLY_ID" U9ATA49N28)" \
  && fail "another comment in place of exists matched" || ok "only /* exists */ stands for exists"

echo "==> build-computer-use-helper.sh --dry-run with a fake keychain"
FAKES="$WORK/fakes"
mkdir -p "$FAKES"
cat > "$FAKES/uname" <<'EOF'
#!/usr/bin/env bash
case "${1:-}" in -m) echo arm64 ;; *) echo Darwin ;; esac
EOF
cat > "$FAKES/security" <<'EOF'
#!/usr/bin/env bash
echo "security $*" >> "$FAKE_LOG"
[[ "$1" == find-identity ]] && cat "$FAKE_IDENTITIES"
exit 0
EOF
cat > "$FAKES/file" <<'EOF'
#!/usr/bin/env bash
case "$*" in *notmacho*) echo "ASCII text" ;; *) echo "Mach-O 64-bit executable arm64" ;; esac
EOF
cat > "$FAKES/lipo" <<'EOF'
#!/usr/bin/env bash
case "$*" in *-verify_arch\ arm64*) exit 0 ;; *-archs*) echo arm64 ;; *) exit 1 ;; esac
EOF
chmod +x "$FAKES"/*
mkdir -p "$WORK/driver" "$WORK/notmacho"
printf '#!/usr/bin/env bash\necho "cua-driver 1.2.3-local"\n' > "$WORK/driver/cua-driver"
printf '#!/usr/bin/env bash\necho "something else"\n' > "$WORK/driver/bad-version"
printf '#!/usr/bin/env bash\necho "cua-driver 1.2.3-local"\n' > "$WORK/notmacho/cua-driver"
chmod +x "$WORK/driver/cua-driver" "$WORK/driver/bad-version" "$WORK/notmacho/cua-driver"

OUT=""
RC=0
# helper <identities fixture text> [NAME=value...] -- [args...]: runs the dry run, sets OUT and RC.
helper() {
  local identities="$1"
  shift
  local envs=()
  while [[ $# -gt 0 && "$1" != -- ]]; do envs+=("$1"); shift; done
  shift
  printf '%s\n' "$identities" > "$WORK/identities"
  : > "$WORK/calls.log"
  RC=0
  OUT="$(env PATH="$FAKES:$PATH" FAKE_LOG="$WORK/calls.log" FAKE_IDENTITIES="$WORK/identities" ${envs[@]+"${envs[@]}"} \
    bash "$ROOT/scripts/build-computer-use-helper.sh" --dry-run "$@" 2>&1)" || RC=$?
}
has() { grep -qF -- "$1" <<<"$OUT"; }
check() {
  local name="$1" want_rc="$2" missing="" text
  shift 2
  for text in "$@"; do has "$text" || missing="$missing [$text]"; done
  if [[ $RC -eq $want_rc && -z "$missing" ]]; then
    ok "$name"
  else
    fail "$name: exit $RC (want $want_rc), missing:${missing:- none}"
    # shellcheck disable=SC2001 # prefix every line of a multi-line capture
    sed 's/^/    | /' <<<"$OUT"
  fi
}

helper "$APPLEDEV" --
check "dev auto, Apple Development only" 0 "signing=identity" "identity_source=auto" "identity_sha1=$H1" \
  "identity_kind=apple-development" "team=from-certificate" "driver_source=pinned" "arch=universal" \
  'leaf[subject.OU] = "<team of the certificate>"'
helper "$APPLEDEV$NL$DEVID_B$NL$DEVID_A" --
check "dev auto prefers Developer ID and pins its team" 0 "identity_sha1=$H3" "team=ALPHA00001" \
  'certificate leaf[subject.OU] = "ALPHA00001"' "note: 2 developer-id identities in the keychain" "GOAT2_CUA_SIGN_IDENTITY"
helper "$FOOTER" --
check "dev auto, empty keychain: ad-hoc with the one-line note" 0 "signing=ad-hoc" "identity_source=none-found" \
  "is signed ad-hoc: macOS ties its Accessibility and Screen Recording grants"
helper "$DEVID_A" -- --ad-hoc
check "dev --ad-hoc" 0 "signing=ad-hoc" "identity_source=ad-hoc-flag"
[[ ! -s "$WORK/calls.log" ]] && ok "dev --ad-hoc never reads the keychain" || fail "dev --ad-hoc called security"
helper "$APPLEDEV$NL$DEVID_A" GOAT2_CUA_SIGN_IDENTITY="$H1" --
check "GOAT2_CUA_SIGN_IDENTITY picks a named identity" 0 "identity_source=explicit" "identity_sha1=$H1"
helper "$DEVID_A" GOAT2_MAC_SIGN_IDENTITY="$H3" GOAT2_CUA_SIGN_IDENTITY="Nobody" --
check "GOAT2_CUA_SIGN_IDENTITY wins over GOAT2_MAC_SIGN_IDENTITY and never falls back" 1 "'Nobody' was not found"
helper "$DEVID_A" -- --sign-identity "Developer ID Application: Alpha Org (ALPHA00001)"
check "--sign-identity by name" 0 "identity_source=explicit" "identity_sha1=$H3"
helper "$DEVID_A" -- --ad-hoc --sign-identity x
check "--ad-hoc with --sign-identity is refused" 2 "cannot be combined"
helper "$DEVID_A" -- --cua-driver "$WORK/driver/cua-driver"
check "local cua-driver: staged, versioned, this Mac's arch" 0 "driver_source=local" "driver_version=1.2.3-local" \
  "driver_path=$(realpath "$WORK/driver/cua-driver")" "arch=arm64" "is not the pinned"
helper "$DEVID_A" GOAT2_LOCAL_CUA_DRIVER="$WORK/driver/cua-driver" -- --arch arm64
check "GOAT2_LOCAL_CUA_DRIVER works like --cua-driver" 0 "driver_source=local"
helper "$DEVID_A" -- --cua-driver "$WORK/driver/bad-version"
check "local driver with an unexpected --version is refused" 1 "expected 'cua-driver <version>'"
helper "$DEVID_A" -- --cua-driver "$WORK/notmacho/cua-driver"
check "local driver that is no Mach-O is refused" 1 "is not a Mach-O executable"
helper "$DEVID_A" -- --cua-driver "$WORK/driver/cua-driver" --arch universal
check "local driver without the requested slices is refused" 1 "lacks the universal slice(s)"
helper "$DEVID_A" -- --cua-driver "$WORK/driver/missing"
check "missing local driver is refused" 1 "is not an executable file"
helper "$RELEASE" -- --channel nightly --cua-driver "$WORK/driver/cua-driver"
check "nightly never takes a local driver" 2 "is for Dev builds only"
helper "$DEVID_A$NL$APPLEDEV" -- --channel nightly
check "nightly auto with only other teams is refused" 1 "requires a Developer ID Application identity for team $RELEASE_TEAM"
helper "$RELEASE$NL$DEVID_A" -- --channel stable
check "stable auto pins the release team" 0 "identity_sha1=$H5" "team=$RELEASE_TEAM" \
  "certificate leaf[field.1.2.840.113635.100.6.1.13] exists"
helper "$RELEASE$NL$DEVID_A" -- --channel stable --sign-identity "$H3"
check "stable with an explicit identity of another team is refused" 1 \
  "needs the Developer ID Application identity of team $RELEASE_TEAM"
helper "$RELEASE" -- --channel nightly --ad-hoc
check "nightly --ad-hoc is refused" 1 "--ad-hoc is dev-only"

# The app ships only darwin-arm64. Exercise the architecture selected by the packager
# with the pinned driver and the release identity, independent of the standalone default.
app_arch="$(sed -n 's/^HELPER_SIGN_ARGS=(.*--arch \([a-z0-9_]*\)).*$/\1/p' "$ROOT/scripts/build-dev-app.sh")"
expect "bundled helper matches darwin-arm64" "$app_arch" arm64
if [[ -n "$app_arch" ]]; then
  helper "$RELEASE" -- --channel nightly --arch "$app_arch"
  check "nightly arm64 keeps the pinned driver and signer" 0 "arch=arm64" "driver_source=pinned" "identity_sha1=$H5"
fi

if [ "$FAILS" -gt 0 ]; then echo "test-mac-sign-identity: $FAILS failure(s)"; exit 1; fi
echo "test-mac-sign-identity: all passed"
