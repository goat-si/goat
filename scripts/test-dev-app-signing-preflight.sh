#!/usr/bin/env bash
# Tests the Developer ID signing preflight of scripts/build-dev-app.sh (--no-install and the remote --build-sha
# half) and the signing decision of scripts/build-computer-use-helper.sh, on any OS, with fake uname, security,
# codesign, launchctl, gh and pnpm. A fake pnpm marks "the build went on past the preflight": pnpm install is the
# first build step after it. Runs a fixture copy of the scripts in a mktemp HOME; never signs, builds or installs.
# The --build-sha cases take this machine's Dev build lock (/tmp/goat2-devbuild.lock) for a second, like a build.
#
# usage: scripts/test-dev-app-signing-preflight.sh
# Checks below read "cond && ok ... || fail ...": ok only echoes, so fail runs exactly when cond is false (SC2015).
# shellcheck disable=SC2015
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
# A git hook hands GIT_DIR to what it starts, and the repositories made below would then be that one.
unset "${!GIT_@}"
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=fixture GIT_AUTHOR_EMAIL=fixture@example.invalid
export GIT_COMMITTER_NAME=fixture GIT_COMMITTER_EMAIL=fixture@example.invalid
unset GOAT2_MAC_SIGN_IDENTITY GOAT2_DEVBUILD_HOST GOAT2_SELF_INSTALL_CHECK_ONLY GOAT2_DEVBUILD_CHECK_ONLY \
  GOAT2_HELPER_SIGNING_CHECK_ONLY GOAT2_HELPER_ARCH

FAILS=0
fail() { echo "FAIL: $*"; FAILS=$((FAILS + 1)); }
ok() { echo "ok: $*"; }

# The team goat2-host pins for release bundles (signature.rs), so no fixture carries its own copy.
RELEASE_TEAM="$(sed -n 's/^pub const GOAT_DEVELOPER_ID_TEAM: &str = "\([A-Z0-9]\{10\}\)";$/\1/p' \
  "$ROOT/crates/goat2-host-cua/src/cua/permissions/signature.rs")"
[[ -n "$RELEASE_TEAM" ]] || { echo "cannot read GOAT_DEVELOPER_ID_TEAM from signature.rs" >&2; exit 1; }
export FAKE_RELEASE_TEAM="$RELEASE_TEAM"  # the fake security below runs inside scripts that set their own RELEASE_TEAM
GOAT_ID="Developer ID Application: GOAT Fixture ($RELEASE_TEAM)"
OTHER_ID="Developer ID Application: Other Org (ABCDE12345)"
APPLEDEV_ID="Apple Development: GOAT Fixture ($RELEASE_TEAM)"

# Fakes. FAKE_KEYCHAIN=unlocked|locked, FAKE_IDENTITY=goat|other|appledev|none, FAKE_CODESIGN=ok|fail; every call
# is appended to $FAKE_LOG.
FAKES="$WORK/fakes"
GH_FAKES="$WORK/gh-fakes"
mkdir -p "$FAKES" "$GH_FAKES"
cat > "$FAKES/uname" <<'EOF'
#!/usr/bin/env bash
case "${1:-}" in -m) echo arm64 ;; *) echo Darwin ;; esac
EOF
cat > "$FAKES/launchctl" <<'EOF'
#!/usr/bin/env bash
echo Background
EOF
cat > "$FAKES/security" <<'EOF'
#!/usr/bin/env bash
echo "security $1" >> "$FAKE_LOG"
case "$1" in
  show-keychain-info)
    [[ "$FAKE_KEYCHAIN" == unlocked ]] && exit 0
    echo "security: SecKeychainCopySettings: User interaction is not allowed." >&2
    exit 36
    ;;
  find-identity)
    case "$FAKE_IDENTITY" in
      goat) printf '  1) %s "Developer ID Application: GOAT Fixture (%s)"\n' AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA "$FAKE_RELEASE_TEAM" ;;
      other) printf '  1) %s "Developer ID Application: Other Org (ABCDE12345)"\n' BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB ;;
      appledev) printf '  1) %s "Apple Development: GOAT Fixture (%s)"\n' CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC "$FAKE_RELEASE_TEAM" ;;
    esac
    printf '     %s valid identities found\n' "$([[ "$FAKE_IDENTITY" == none ]] && echo 0 || echo 1)"
    exit 0
    ;;
esac
exit 1
EOF
cat > "$FAKES/codesign" <<'EOF'
#!/usr/bin/env bash
echo "codesign $1" >> "$FAKE_LOG"
for arg in "$@"; do [[ "$arg" == --verify ]] && exit 0; done
[[ "$FAKE_CODESIGN" == ok ]] && exit 0
echo "goat2-preflight: errSecInternalComponent" >&2
exit 1
EOF
cat > "$FAKES/pnpm" <<'EOF'
#!/usr/bin/env bash
echo "FAKE pnpm reached: $*"
exit 97
EOF
printf '#!/usr/bin/env bash\nexit 0\n' > "$GH_FAKES/gh"
chmod +x "$FAKES"/* "$GH_FAKES/gh"

# A PATH without gh: links to the tools the scripts call before pnpm, and the fakes.
NOGH_BIN="$WORK/nogh-bin"
mkdir -p "$NOGH_BIN"
for tool in bash git sed cut date hostname renice realpath dirname basename cat mkdir rmdir rm grep sort head tail \
  tr awk cp mktemp sleep env id ls wc; do
  src="$(command -v "$tool" || true)"
  [[ -n "$src" ]] && ln -s "$src" "$NOGH_BIN/$tool"
done

# Fixture: HOME with the merge checkout ~/Developer/goat2 holding this checkout's scripts, committed.
TEST_HOME="$WORK/home"
FIX="$TEST_HOME/Developer/goat2"
mkdir -p "$FIX/scripts/release" "$FIX/scripts/lib" "$FIX/crates/goat2-host-cua/src/cua/permissions"
cp "$ROOT/scripts/build-dev-app.sh" "$ROOT/scripts/build-computer-use-helper.sh" "$FIX/scripts/"
cp "$ROOT/scripts/release/mac-runner-preflight.sh" "$FIX/scripts/release/"
cp "$ROOT/scripts/lib/mac-sign-identity.sh" "$FIX/scripts/lib/"
cp "$ROOT/crates/goat2-host-cua/src/cua/permissions/signature.rs" "$FIX/crates/goat2-host-cua/src/cua/permissions/"
# The committed Ed25519 release public key: Nightly and Stable builds refuse to start without one.
mkdir -p "$FIX/apps/desktop/resources"
cp "$ROOT/apps/desktop/resources/release-public-key.pem" "$FIX/apps/desktop/resources/"
git -C "$FIX" init -q -b goat2
git -C "$FIX" add -A
git -C "$FIX" commit -q -m fixture
FIX_SHA="$(git -C "$FIX" rev-parse HEAD)"

OUT=""
RC=0
ELAPSED=0
# run <keychain> <identity> <codesign> <path> <command...>: runs it with HOME=$TEST_HOME, sets OUT, RC, ELAPSED.
run() {
  local keychain="$1" identity="$2" codesign="$3" path="$4" start
  shift 4
  : > "$WORK/calls.log"
  start="$(date +%s)"
  RC=0
  OUT="$(HOME="$TEST_HOME" PATH="$path" FAKE_LOG="$WORK/calls.log" FAKE_KEYCHAIN="$keychain" \
    FAKE_IDENTITY="$identity" FAKE_CODESIGN="$codesign" "$@" < /dev/null 2>&1)" || RC=$?
  ELAPSED=$(( $(date +%s) - start ))
}
FULL_PATH="$FAKES:$GH_FAKES:$PATH"
build() { run "$1" "$2" "$3" "$FULL_PATH" bash "$FIX/scripts/build-dev-app.sh" --no-install "${@:4}"; }
helper() { run "$1" "$2" "$3" "$FULL_PATH" env GOAT2_HELPER_SIGNING_CHECK_ONLY=1 bash "$FIX/scripts/build-computer-use-helper.sh" "${@:4}"; }
has() { grep -qF -- "$1" <<<"$OUT"; }
show() { local line; while IFS= read -r line; do printf '    | %s\n' "$line"; done <<<"$OUT"; }
# fast_fail <name> <expected text...>: nonzero, within 10 s, never reached pnpm, prints every expected text.
fast_fail() {
  local name="$1" text missing=""
  shift
  for text in "$@"; do has "$text" || missing="$missing [$text]"; done
  if [[ $RC -ne 0 && $ELAPSED -le 10 && -z "$missing" ]] && ! has "FAKE pnpm reached"; then
    ok "$name (exit $RC in ${ELAPSED}s)"
  else
    fail "$name: exit $RC in ${ELAPSED}s, missing:${missing:- none}"; show
  fi
}
# went_on <name>: passed the preflight and reached pnpm install, the first build step.
went_on() {
  if [[ $RC -eq 97 ]] && has "FAKE pnpm reached: install --frozen-lockfile"; then ok "$1"; else fail "$1: exit $RC"; show; fi
}
no_keychain_calls() {
  [[ ! -s "$WORK/calls.log" ]] && ! has "signing preflight" && ok "$1: no security/codesign call" \
    || { fail "$1: the keychain was touched"; sed 's/^/    | /' "$WORK/calls.log"; }
}
GUI_HINT="Run the build from the logged-in GUI session"

echo "==> build-dev-app.sh --no-install: Developer ID builds"
build locked goat fail --channel nightly
fast_fail "nightly, locked keychain" "FAIL  login keychain is locked or unreachable" "$GUI_HINT" "GOAT 2 (Nightly) needs Developer ID signing"
build unlocked none ok --channel nightly
fast_fail "nightly, no Developer ID identity" "FAIL  no Developer ID Application identity for team $RELEASE_TEAM" "$GUI_HINT"
build unlocked goat fail --channel stable --sign-identity auto
fast_fail "stable auto, codesign refused (errSecInternalComponent)" "FAIL  codesign could not sign a scratch binary (30s limit)" "GOAT 2 needs Developer ID signing"
build unlocked other ok --channel nightly --sign-identity "$OTHER_ID"
fast_fail "nightly, explicit identity of another team" "is not a Developer ID Application identity of team $RELEASE_TEAM"
build unlocked appledev ok --channel stable --sign-identity "$APPLEDEV_ID"
fast_fail "stable, explicit Apple Development identity of the team" "is not a Developer ID Application identity of team $RELEASE_TEAM"
build unlocked goat ok --channel nightly
went_on "nightly, unlocked keychain, identity, codesign works: the build goes on"
has "ok    codesign can use the private key unattended" && ok "nightly happy path reports the codesign probe" \
  || { fail "nightly happy path: no codesign probe line"; show; }
grep -q '^codesign --force' "$WORK/calls.log" && ok "nightly happy path ran a real codesign" \
  || fail "nightly happy path: codesign was never asked to sign"
build unlocked goat ok --channel stable --sign-identity "$GOAT_ID"
went_on "stable, explicit GOAT identity: the build goes on"

echo "==> build-dev-app.sh: the release public key (P1 backlog: a hand-built Nightly could never update)"
KEY="$FIX/apps/desktop/resources/release-public-key.pem"
mv "$KEY" "$WORK/release-public-key.pem"
build unlocked goat ok --channel nightly
fast_fail "nightly without apps/desktop/resources/release-public-key.pem" "no Ed25519 release public key" "GOAT2_RELEASE_PUBLIC_KEY_FILE"
run unlocked goat ok "$FULL_PATH" env GOAT2_RELEASE_PUBLIC_KEY_FILE="$WORK/release-public-key.pem" bash "$FIX/scripts/build-dev-app.sh" --no-install --channel nightly
went_on "nightly with GOAT2_RELEASE_PUBLIC_KEY_FILE and no committed key: the build goes on"
has "release public key: $WORK/release-public-key.pem" && ok "nightly names the key it bundles" || { fail "nightly: key source not shown"; show; }
echo "not a key" > "$KEY"
build unlocked goat ok --channel stable --sign-identity "$GOAT_ID"
fast_fail "stable with a release-public-key.pem that is no PEM public key" "is not a PEM public key of at most 16 KiB"
if command -v node >/dev/null 2>&1 && command -v openssl >/dev/null 2>&1 &&
  openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 2>/dev/null | openssl pkey -pubout > "$KEY" 2>/dev/null; then
  build unlocked goat ok --channel nightly
  fast_fail "nightly with a P-256 public key (the app takes Ed25519 only)" "Ed25519 SPKI only"
else
  echo "skip: no node or openssl here for the non-Ed25519 key case"
fi
run unlocked goat ok "$FULL_PATH" env GOAT2_RELEASE_PUBLIC_KEY_FILE="$WORK/no-such-key.pem" bash "$FIX/scripts/build-dev-app.sh" --no-install --channel nightly
fast_fail "nightly with GOAT2_RELEASE_PUBLIC_KEY_FILE naming a missing file (no fallback)" "which is not a file"
rm "$KEY"
build locked none fail --channel dev
went_on "dev without a release public key: the build goes on (Dev does not take official updates)"
mv "$WORK/release-public-key.pem" "$KEY"

echo "==> build-dev-app.sh: gh on PATH"
# A gh only in a folder the preflight adds for itself (~/.local/bin) is not on the build's PATH: still refused.
mkdir -p "$TEST_HOME/.local/bin"
cp "$GH_FAKES/gh" "$TEST_HOME/.local/bin/gh"
run unlocked goat ok "$FAKES:$NOGH_BIN" bash "$FIX/scripts/build-dev-app.sh" --no-install --channel nightly
if [[ -x /opt/homebrew/bin/gh ]]; then
  went_on "nightly without gh on PATH: /opt/homebrew/bin/gh is added"
else
  fast_fail "nightly without gh on PATH (only in ~/.local/bin, no /opt/homebrew/bin/gh)" "FAIL  gh is not on the build's PATH"
fi

# only_identity_listing <name>: the keychain was read for its identity list and nothing else (no codesign probe).
only_identity_listing() {
  ! grep -qv '^security find-identity' "$WORK/calls.log" && ! has "signing preflight" \
    && ok "$1: only the identity list was read" || { fail "$1: more than the identity list"; sed 's/^/    | /' "$WORK/calls.log"; }
}

echo "==> build-dev-app.sh: Dev picks this Mac's own certificate, any team, else builds ad-hoc"
build locked none fail --channel dev
went_on "dev (default auto), no identity: the build goes on"
only_identity_listing "dev default, no identity"
has "is signed ad-hoc" && ok "dev default, no identity: the ad-hoc note" || { fail "dev default: no ad-hoc note"; show; }
build locked none fail --channel dev --ad-hoc
went_on "dev --ad-hoc: the build goes on"
no_keychain_calls "dev --ad-hoc"
build locked none fail --channel dev --sign-identity auto
went_on "dev --sign-identity auto: the build goes on"
only_identity_listing "dev auto, no identity"
build locked other fail --channel dev
went_on "dev auto, another team's identity, locked keychain: the build goes on ad-hoc"
has "cannot sign with 'Developer ID Application: Other Org (ABCDE12345)'" && has "builds ad-hoc" \
  && ok "dev auto, locked keychain: says why it builds ad-hoc" || { fail "dev auto locked: no fallback notice"; show; }
build unlocked other ok --channel dev
went_on "dev auto, another team's identity, signing works: the build goes on"
has "==> signing: Developer ID Application: Other Org (ABCDE12345) (auto)" \
  && ok "dev auto signs with any maintainer's Developer ID" || { fail "dev auto: other team not picked"; show; }
build unlocked appledev ok --channel dev
went_on "dev auto, Apple Development identity, signing works: the build goes on"
has "==> signing: Apple Development: GOAT Fixture ($RELEASE_TEAM) (auto)" \
  && ok "dev auto signs with an Apple Development identity" || { fail "dev auto: Apple Development not picked"; show; }
build unlocked other ok --channel dev --sign-identity "$OTHER_ID"
went_on "dev, explicit identity of another team, signing works: the build goes on"
build unlocked goat ok --channel dev --sign-identity "No Such Identity"
fast_fail "dev, explicit identity missing" "is not a valid codesigning identity"
build locked goat fail --channel dev --sign-identity "$GOAT_ID"
fast_fail "dev, explicit identity, locked keychain" "FAIL  login keychain is locked or unreachable" "$GUI_HINT"

echo "==> build-dev-app.sh --build-sha (the remote half on the build Mac)"
if [[ -e /tmp/goat2-devbuild.lock ]]; then
  fail "/tmp/goat2-devbuild.lock is held by a Dev build on this machine; rerun when it ends"
else
  REMOTE_COPY="$TEST_HOME/.cache/goat2/.goat2-build-dev-app.fixture.sh"
  mkdir -p "$(dirname "$REMOTE_COPY")"
  cp "$FIX/scripts/build-dev-app.sh" "$REMOTE_COPY"
  run locked goat fail "$FULL_PATH" bash "$REMOTE_COPY" --channel nightly --build-sha "$FIX_SHA" --out-tag fixture --skip-tests
  fast_fail "remote half, nightly, locked keychain" "FAIL  login keychain is locked or unreachable" "$GUI_HINT"
  [[ ! -e /tmp/goat2-devbuild.lock ]] && ok "remote half released the Dev build lock" || fail "remote half left /tmp/goat2-devbuild.lock"
  run unlocked goat ok "$FULL_PATH" bash "$REMOTE_COPY" --channel nightly --build-sha "$FIX_SHA" --out-tag fixture --skip-tests
  went_on "remote half, nightly, signing works: the build goes on"
  [[ ! -e /tmp/goat2-devbuild.lock ]] && ok "remote half released the Dev build lock" || fail "remote half left /tmp/goat2-devbuild.lock"
fi

echo "==> build-dev-app.sh: Electron fuse overrides (Node inspector never in Nightly/Stable; RunAsNode stays on, Decision B1)"
for channel in nightly stable; do
  run unlocked goat ok "$FULL_PATH" env GOAT2_DEV_INSPECT=1 bash "$FIX/scripts/build-dev-app.sh" --no-install --channel "$channel" --sign-identity "$GOAT_ID"
  fast_fail "$channel with GOAT2_DEV_INSPECT=1" "GOAT2_DEV_INSPECT=1 is for Dev builds only"
done
run locked none fail "$FULL_PATH" env GOAT2_DEV_INSPECT=1 bash "$FIX/scripts/build-dev-app.sh" --no-install --channel dev
went_on "dev with GOAT2_DEV_INSPECT=1: the build goes on"
for channel in dev nightly; do
  run unlocked goat ok "$FULL_PATH" env GOAT2_ELECTRON_RUN_AS_NODE=0 bash "$FIX/scripts/build-dev-app.sh" --no-install --channel "$channel" --sign-identity "$GOAT_ID"
  fast_fail "$channel with GOAT2_ELECTRON_RUN_AS_NODE=0" "GOAT2_ELECTRON_RUN_AS_NODE=0 would ship an app whose helpers cannot start"
done
run locked none fail "$FULL_PATH" env GOAT2_ELECTRON_RUN_AS_NODE=yes bash "$FIX/scripts/build-dev-app.sh" --no-install --channel dev
fast_fail "dev with GOAT2_ELECTRON_RUN_AS_NODE=yes" "GOAT2_ELECTRON_RUN_AS_NODE must be unset or 1"
run locked none fail "$FULL_PATH" env GOAT2_ELECTRON_RUN_AS_NODE=1 bash "$FIX/scripts/build-dev-app.sh" --no-install --channel dev
went_on "dev with GOAT2_ELECTRON_RUN_AS_NODE=1: the build goes on"

echo "==> build-computer-use-helper.sh signing decision"
helper locked goat fail --channel nightly
fast_fail "helper nightly auto, locked keychain" "this session cannot sign" "FAIL  login keychain is locked or unreachable"
has "signing: ad-hoc" && fail "helper nightly fell back to ad-hoc" || ok "helper nightly never falls back to ad-hoc"
helper unlocked none ok --channel stable
fast_fail "helper stable auto, no identity" "requires a Developer ID Application identity for team $RELEASE_TEAM"
helper locked goat fail --channel nightly --identity "$GOAT_ID"
fast_fail "helper nightly explicit identity, locked keychain" "this session cannot sign"
helper locked goat fail --channel dev --identity "$GOAT_ID"
fast_fail "helper dev explicit identity, locked keychain (never falls back)" "this session cannot sign"
helper unlocked goat ok --channel nightly
[[ $RC -eq 0 ]] && has "signing: developer-id $RELEASE_TEAM" && ok "helper nightly auto, signing works: Developer ID" \
  || { fail "helper nightly happy path: exit $RC"; show; }
helper locked goat fail --channel dev
[[ $RC -eq 0 ]] && has "signing: ad-hoc" && has "falling back cleanly to ad-hoc" \
  && ok "helper dev auto, locked keychain: clean ad-hoc fallback" || { fail "helper dev auto fallback: exit $RC"; show; }
helper unlocked goat ok --channel dev
[[ $RC -eq 0 ]] && has "signing: developer-id $RELEASE_TEAM" && ok "helper dev auto, signing works: Developer ID" \
  || { fail "helper dev happy path: exit $RC"; show; }
helper unlocked other ok --channel dev
[[ $RC -eq 0 ]] && has "signing: developer-id ABCDE12345" && ok "helper dev auto signs with any maintainer's team" \
  || { fail "helper dev auto, other team: exit $RC"; show; }
helper unlocked appledev ok --channel dev
[[ $RC -eq 0 ]] && has "signing: apple-development team-from-certificate" \
  && ok "helper dev auto signs with Apple Development" || { fail "helper dev auto, Apple Development: exit $RC"; show; }
helper unlocked other ok --channel nightly
fast_fail "helper nightly auto with only another team's Developer ID" "requires a Developer ID Application identity for team $RELEASE_TEAM"
helper locked none fail --channel dev --ad-hoc
[[ $RC -eq 0 ]] && has "signing: ad-hoc" && ok "helper dev --ad-hoc: ad-hoc" || { fail "helper dev --ad-hoc: exit $RC"; show; }
no_keychain_calls "helper dev --ad-hoc"

if [ "$FAILS" -gt 0 ]; then echo "test-dev-app-signing-preflight: $FAILS failure(s)"; exit 1; fi
echo "test-dev-app-signing-preflight: all passed"
