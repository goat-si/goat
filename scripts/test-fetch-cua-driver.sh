#!/usr/bin/env bash
# Harness for scripts/fetch-cua-driver.sh + scripts/release/ensure-gh.sh, offline: a fake gh (logs its argv and whether
# a token reached it, passes "attestation verify" unless told not to, refuses anything else) and a fake curl that serves
# the pinned gh archive and the fake driver release (archive, SHA256SUMS, provenance bundle) from temp dirs. Copies of
# the scripts run in a scratch tree; only the copies' pinned driver sha256 and gh checksum line are rewritten to the
# fakes' hashes. The driver comes from the public goat-si/goat-cu-releases repo over plain HTTPS, and its provenance is
# checked offline from the mirrored Sigstore bundle, so neither step may use a GitHub token.
# usage: scripts/test-fetch-cua-driver.sh
# Checks read "cond && ok ... || fail ...": ok only echoes, so fail runs exactly when cond is false (SC2015).
# shellcheck disable=SC2015
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
FAILS=0
ok() { echo "ok   $*"; }
fail() { echo "FAIL $*"; FAILS=$((FAILS + 1)); }

# System tools without gh or curl: every executable of the usual dirs except those two. SYS_NOUNZIP also lacks
# unzip, SYS_NOZIP lacks unzip and python3 (like Git Bash on GitHub's Windows runners, which has neither).
SYS="$WORK/sys"; SYS_NOUNZIP="$WORK/sys-nounzip"; SYS_NOZIP="$WORK/sys-nozip"
mkdir -p "$SYS" "$SYS_NOUNZIP" "$SYS_NOZIP"
for d in /usr/local/bin /usr/bin /bin /usr/sbin /sbin; do
  [[ -d "$d" ]] || continue
  for f in "$d"/*; do
    n="${f##*/}"
    [[ "$n" == gh || "$n" == curl || -e "$SYS/$n" || ! -x "$f" ]] && continue
    ln -s "$f" "$SYS/$n"
    [[ "$n" == unzip* ]] && continue
    ln -s "$f" "$SYS_NOUNZIP/$n"
    [[ "$n" == python3* ]] && continue
    ln -s "$f" "$SYS_NOZIP/$n"
  done
done
PY3="$(command -v python3)" || { echo "python3 is needed for the zip fakes" >&2; exit 1; }
command -v zip >/dev/null || { echo "zip is needed to build the fake Windows archives" >&2; exit 1; }

TAG="$(sed -n 's/^TAG="\(.*\)"$/\1/p' "$ROOT/scripts/fetch-cua-driver.sh")"
VERSION="$(sed -n 's/^VERSION="\(.*\)"$/\1/p' "$ROOT/scripts/fetch-cua-driver.sh")"
[[ -n "$TAG" && -n "$VERSION" ]] || { echo "cannot read TAG/VERSION from fetch-cua-driver.sh" >&2; exit 1; }

# Fake driver release: fake curl hands out the archive, SHA256SUMS and the provenance bundle in $REL/current;
# use_driver <platform> fills it.
REL="$WORK/release"; mkdir -p "$REL/pkg" "$REL/winpkg"
printf '#!/bin/sh\necho "cua-driver %s"\n' "$VERSION" > "$REL/pkg/cua-driver"
chmod +x "$REL/pkg/cua-driver"
cp "$REL/pkg/cua-driver" "$REL/winpkg/cua-driver.exe"
use_driver() {
  DRIVER_PLATFORM="$1"
  rm -rf "$REL/current"; mkdir -p "$REL/current"
  case "$DRIVER_PLATFORM" in
    windows-*)
      DRIVER_ARCHIVE="cua-driver-rs-${VERSION}-${DRIVER_PLATFORM}-binary.zip"
      (cd "$REL/winpkg" && zip -q "$REL/current/$DRIVER_ARCHIVE" cua-driver.exe) ;;
    *)
      DRIVER_ARCHIVE="cua-driver-rs-${VERSION}-${DRIVER_PLATFORM}-binary.tar.gz"
      tar czf "$REL/current/$DRIVER_ARCHIVE" -C "$REL/pkg" cua-driver ;;
  esac
  DRIVER_SHA="$(sha256sum "$REL/current/$DRIVER_ARCHIVE" | cut -d' ' -f1)"
  echo "$DRIVER_SHA  $DRIVER_ARCHIVE" > "$REL/current/SHA256SUMS"
  echo '{"fake":"sigstore bundle"}' > "$REL/current/$BUNDLE"
}
BUNDLE="cua-driver-rs-${VERSION}.intoto.jsonl"
REL_URL="https://github.com/goat-si/goat-cu-releases/releases/download/$TAG"
use_driver linux-x86_64

cat > "$WORK/fake-gh" <<EOF
#!/usr/bin/env bash
echo "\$0|token=\${GH_TOKEN:+set}\${GITHUB_TOKEN:+set}|\$*" >> "$WORK/gh.log"
case "\$1 \${2:-}" in
  "--version ") echo "gh version 2.106.1 (fake)" ;;
  "attestation verify")
    [[ "\${3:-}" == --help ]] && {
      echo "  --bundle string  --source-digest string  --source-ref string  --signer-workflow string"; exit 0; }
    exit "\${FAKE_ATTEST_RC:-0}" ;;
  *) echo "fake gh: unexpected \$*" >&2; exit 9 ;;
esac
EOF
chmod +x "$WORK/fake-gh"
# An installed gh older than gh attestation (Ubuntu's 2.45): logs its argv, knows no attestation command.
mkdir -p "$WORK/oldgh"
cat > "$WORK/oldgh/gh" <<EOF
#!/usr/bin/env bash
echo "\$0|\$*" >> "$WORK/oldgh.log"
[[ "\$1" == --version ]] && { echo "gh version 2.45.0 (old)"; exit 0; }
echo "unknown command \"\$1\" for \"gh\"" >&2; exit 1
EOF
chmod +x "$WORK/oldgh/gh"
# An installed gh that verifies bundles but predates --source-ref: same fake, its help without that flag.
mkdir -p "$WORK/nosrcref"
sed 's/  --source-ref string//' "$WORK/fake-gh" > "$WORK/nosrcref/gh"
chmod +x "$WORK/nosrcref/gh"

# Windows stand-ins. uname reports MINGW64/x86_64. cygpath -w adds a WIN: prefix the fakes below strip, so they
# prove they got the Windows form; cygpath -u maps SYSTEMROOT='D:\WinRoot' to $WORK/win. tar.exe under it plays
# Windows' bsdtar and powershell.exe plays Expand-Archive; both extract with python3 by absolute path, keeping modes.
FAKEWIN="$WORK/fakewin"; mkdir -p "$FAKEWIN/uname" "$FAKEWIN/cygpath" "$FAKEWIN/ps" "$WORK/win/System32"
cat > "$FAKEWIN/uname/uname" <<'EOF'
#!/usr/bin/env bash
case "${1:-}" in -m) echo x86_64 ;; *) echo MINGW64_NT-10.0-26100 ;; esac
EOF
cat > "$FAKEWIN/cygpath/cygpath" <<EOF
#!/usr/bin/env bash
case "\$1" in
  -u) if [[ "\$2" == 'D:\\WinRoot' ]]; then echo "$WORK/win"; else echo "\${2#WIN:}"; fi ;;
  -w) echo "WIN:\$2" ;;
  *) echo "fake cygpath: unexpected \$*" >&2; exit 9 ;;
esac
EOF
cat > "$WORK/unzip.py" <<'EOF'
import os, re, sys, zipfile
def extract(archive, dest):
    with zipfile.ZipFile(archive) as z:
        for info in z.infolist():
            path = z.extract(info, dest)
            mode = (info.external_attr >> 16) & 0o777
            if mode:
                os.chmod(path, mode)
if sys.argv[1] == "ps":
    lit = r"'((?:[^']|'')*)'"
    if sys.argv[2:5] != ["-NoProfile", "-NonInteractive", "-Command"] or len(sys.argv) != 6:
        sys.exit("fake powershell.exe: unexpected args %r" % sys.argv[2:])
    m = re.fullmatch(r"\$ErrorActionPreference = 'Stop'; Expand-Archive -Force -LiteralPath " + lit
                     + " -DestinationPath " + lit, sys.argv[5])
    if not m:
        sys.exit("fake powershell.exe: unexpected command %r" % sys.argv[5])
    extract(m.group(1).replace("''", "'"), m.group(2).replace("''", "'"))
else:
    extract(sys.argv[2], sys.argv[3])
EOF
cat > "$WORK/win/System32/tar.exe" <<EOF
#!/usr/bin/env bash
echo "\$*" >> "$WORK/wintar.log"
[[ \$# -eq 4 && "\$1" == -xf && "\$2" == WIN:* && "\$3" == -C && "\$4" == WIN:* ]] || {
  echo "fake tar.exe: unexpected \$*" >&2; exit 9; }
exec "$PY3" "$WORK/unzip.py" x "\${2#WIN:}" "\${4#WIN:}"
EOF
cat > "$FAKEWIN/ps/powershell.exe" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$@" >> "$WORK/ps.log"
exec "$PY3" "$WORK/unzip.py" ps "\$@"
EOF
chmod +x "$FAKEWIN/uname/uname" "$FAKEWIN/cygpath/cygpath" "$WORK/win/System32/tar.exe" "$FAKEWIN/ps/powershell.exe"

# The pinned gh archive this host would download, rebuilt around the fake gh.
SERVE="$WORK/serve"; mkdir -p "$SERVE"
# serve_gh <spec>: builds the archive of <spec> ("<asset> <inner path>") around the fake gh; prints its sha256.
serve_gh() {
  local asset="${1%% *}" inner="${1#* }" t="$SERVE/tree-${1%% *}"
  mkdir -p "$t/$(dirname "$inner")"
  cp "$WORK/fake-gh" "$t/$inner"
  case "$asset" in
    *.zip) (cd "$t" && zip -qr "$SERVE/$asset" .) ;;
    *) tar czf "$SERVE/$asset" -C "$t" . ;;
  esac
  sha256sum "$SERVE/$asset" | cut -d' ' -f1
}
GH_SPEC="$(source "$ROOT/scripts/release/ensure-gh.sh" && _goat2_gh_asset)"
GH_ASSET="${GH_SPEC%% *}"; GH_INNER="${GH_SPEC#* }"
FAKE_GH_SHA="$(serve_gh "$GH_SPEC")"
WIN_GH_SPEC="$(PATH="$FAKEWIN/uname:$PATH" bash -c 'source "$1" && _goat2_gh_asset' _ "$ROOT/scripts/release/ensure-gh.sh")"
WIN_GH_ASSET="${WIN_GH_SPEC%% *}"; WIN_GH_INNER="${WIN_GH_SPEC#* }"
[[ "$WIN_GH_ASSET" == *_windows_amd64.zip ]] || { echo "unexpected Windows gh asset: $WIN_GH_SPEC" >&2; exit 1; }
FAKE_WIN_GH_SHA="$(serve_gh "$WIN_GH_SPEC")"

mkdir -p "$WORK/curlbin"
cat > "$WORK/curlbin/curl" <<EOF
#!/usr/bin/env bash
out=""; url=""
while [[ \$# -gt 0 ]]; do
  case "\$1" in -o) out="\$2"; shift 2 ;; -*) shift ;; *) url="\$1"; shift ;; esac
done
echo "\$url" >> "$WORK/curl.log"
if [[ -f "$REL/current/\${url##*/}" ]]; then cp "$REL/current/\${url##*/}" "\$out"; else cp "$SERVE/\${url##*/}" "\$out"; fi
EOF
chmod +x "$WORK/curlbin/curl"
mkdir -p "$WORK/pathgh"; cp "$WORK/fake-gh" "$WORK/pathgh/gh"

# tree <name> <checksum line mode: real|fake|fakewin|missing>: a scratch copy of the two scripts, pinning the
# current fake driver's sha256 for $DRIVER_PLATFORM.
tree() {
  local t="$WORK/$1"
  mkdir -p "$t/scripts/release"
  cp "$ROOT/scripts/release/ensure-gh.sh" "$t/scripts/release/"
  awk -v p="$DRIVER_PLATFORM" -v s="$DRIVER_SHA" '
    $1 == p ")" { hit = 1 } hit && /SHA256=/ { sub(/SHA256=.*/, "SHA256=" s); hit = 0 } { print }
  ' "$ROOT/scripts/fetch-cua-driver.sh" > "$t/scripts/fetch-cua-driver.sh"
  case "$2" in
    real) cp "$ROOT/scripts/release/gh-checksums.txt" "$t/scripts/release/" ;;
    fake) awk -v a="$GH_ASSET" -v s="$FAKE_GH_SHA" '$2 == a { $0 = s "  " a } { print }' \
            "$ROOT/scripts/release/gh-checksums.txt" > "$t/scripts/release/gh-checksums.txt" ;;
    fakewin) awk -v a="$WIN_GH_ASSET" -v s="$FAKE_WIN_GH_SHA" '$2 == a { $0 = s "  " a } { print }' \
            "$ROOT/scripts/release/gh-checksums.txt" > "$t/scripts/release/gh-checksums.txt" ;;
    missing) awk -v a="$GH_ASSET" '$2 != a' "$ROOT/scripts/release/gh-checksums.txt" > "$t/scripts/release/gh-checksums.txt" ;;
  esac
  echo "$t"
}

# run <tree> <PATH> [extra env...]: runs the copied fetch script into $RUN_DEST (default $WORK/dest);
# stdout -> out, stderr -> err, status -> rc.
run() {
  local t="$1" p="$2"; shift 2
  : > "$WORK/gh.log"; : > "$WORK/curl.log"; : > "$WORK/wintar.log"; : > "$WORK/ps.log"
  local dest="${RUN_DEST:-$WORK/dest}"
  rm -rf "$WORK/rt" "$dest"; mkdir -p "$WORK/rt" "$WORK/home"
  rc=0
  env -i HOME="$WORK/home" PATH="$p" RUNNER_TEMP="$WORK/rt" GH_TOKEN=test-token-not-real \
    GITHUB_TOKEN=test-token-not-real "$@" \
    bash "$t/scripts/fetch-cua-driver.sh" --platform "$DRIVER_PLATFORM" "$dest" \
    > "$WORK/out" 2> "$WORK/err" || rc=$?
}
no_tmp_left() { [[ -z "$(ls -A "$WORK/rt")" ]]; }
# driver_urls: the three release assets, each fetched once from the public mirror, in this order.
driver_urls() { printf '%s\n' "$REL_URL/$DRIVER_ARCHIVE" "$REL_URL/SHA256SUMS" "$REL_URL/$BUNDLE"; }
# verify_line <gh path regex>: the one attestation verify call, offline from the bundle and with no token, pinned
# to the commit, the release tag's ref and goat-cu's workflow.
verify_line() {
  echo "^$1\|token=\|attestation verify $DRIVER_ARCHIVE --bundle $BUNDLE -R goat-si/goat-cu --source-digest [0-9a-f]{40} --source-ref refs/tags/$TAG --signer-workflow goat-si/goat-cu/.github/workflows/goat-ci.yml\$"
}
NOGH="$WORK/curlbin:$SYS"
URL="https://github.com/cli/cli/releases/download/v2.106.1/$GH_ASSET"

echo "# 1. no gh on PATH, downloaded archive does not match the committed sha256: fail closed"
T=$(tree t1 real)
run "$T" "$NOGH"
[[ $rc -ne 0 ]] && ok "exits $rc" || fail "exit 0 on a checksum mismatch"
grep -q "refusing it" "$WORK/err" && ok "says it refuses the archive" || fail "no refusal: $(cat "$WORK/err")"
[[ "$(cat "$WORK/curl.log")" == "$URL" ]] && ok "fetched only $URL" || fail "curl log: $(cat "$WORK/curl.log")"
[[ ! -s "$WORK/gh.log" ]] && ok "no gh ran" || fail "gh ran: $(cat "$WORK/gh.log")"
[[ ! -e "$WORK/dest/cua-driver" ]] && ok "no driver extracted" || fail "driver extracted"
no_tmp_left && ok "temp dir removed" || fail "left in RUNNER_TEMP: $(ls -A "$WORK/rt")"

echo "# 1b. no gh on PATH, no committed sha256 for this asset: fail closed before any download"
T=$(tree t1b missing)
run "$T" "$NOGH"
[[ $rc -ne 0 ]] && ok "exits $rc" || fail "exit 0 without a checksum line"
[[ ! -s "$WORK/curl.log" && ! -s "$WORK/gh.log" ]] && ok "nothing downloaded, no gh ran" || fail "curl/gh ran"

echo "# 2. no gh on PATH, matching sha256: curl fetches the release from the public mirror, the downloaded gh checks it"
T=$(tree t2 fake)
run "$T" "$NOGH"
[[ $rc -eq 0 ]] && ok "exits 0" || fail "exit $rc: $(cat "$WORK/err")"
[[ "$(cat "$WORK/out")" == "$WORK/dest/cua-driver" ]] && ok "prints the driver path" || fail "stdout: $(cat "$WORK/out")"
DL_GH="^$WORK/rt/goat2-gh\.[^/]*/x/$GH_INNER\|token=[a-z]*\|"
grep -Eq "$DL_GH--version\$" "$WORK/gh.log" && ok "downloaded gh version checked" || fail "no version check"
[[ "$(cat "$WORK/curl.log")" == "$(printf '%s\n' "$URL"; driver_urls)" ]] \
  && ok "curl fetched gh, then archive, SHA256SUMS and bundle from goat-si/goat-cu-releases" \
  || fail "curl log: $(cat "$WORK/curl.log")"
grep -Eq "$(verify_line "$WORK/rt/goat2-gh\.[^/]*/x/$GH_INNER")" "$WORK/gh.log" \
  && ok "downloaded gh verified the provenance offline from the bundle, with no token" \
  || fail "attestation verify: $(cat "$WORK/gh.log")"
[[ "$(wc -l < "$WORK/gh.log")" -eq 2 ]] && ok "exactly those two gh calls (no release download)" \
  || fail "gh log: $(cat "$WORK/gh.log")"
! grep -q 'github.com/goat-si/goat-cu/' "$WORK/curl.log" && ok "nothing fetched from the private source repo" \
  || fail "curl log: $(cat "$WORK/curl.log")"
no_tmp_left && ok "temp dir removed" || fail "left in RUNNER_TEMP: $(ls -A "$WORK/rt")"

echo "# 2b. downloaded gh: a failing attestation still fails the fetch"
run "$T" "$NOGH" FAKE_ATTEST_RC=1
[[ $rc -ne 0 ]] && ok "exits $rc" || fail "exit 0 with a failed attestation"
[[ ! -e "$WORK/dest/cua-driver" ]] && ok "no driver extracted" || fail "driver extracted"

echo "# 2c. the mirror's SHA256SUMS does not list the pinned hash: fail closed"
echo "0000000000000000000000000000000000000000000000000000000000000000  $DRIVER_ARCHIVE" > "$REL/current/SHA256SUMS"
run "$T" "$NOGH"
[[ $rc -ne 0 ]] && ok "exits $rc" || fail "exit 0 with a SHA256SUMS that does not list the pin"
grep -q "does not list" "$WORK/err" && ok "says SHA256SUMS does not list the pin" || fail "stderr: $(cat "$WORK/err")"
[[ ! -e "$WORK/dest/cua-driver" ]] && ok "no driver extracted" || fail "driver extracted"

echo "# 2d. a tampered mirror (other archive, SHA256SUMS rewritten to match it): the committed pin refuses it"
printf '#!/bin/sh\necho "cua-driver %s"\necho tampered\n' "$VERSION" > "$REL/pkg/cua-driver"
tar czf "$REL/current/$DRIVER_ARCHIVE" -C "$REL/pkg" cua-driver
echo "$(sha256sum "$REL/current/$DRIVER_ARCHIVE" | cut -d' ' -f1)  $DRIVER_ARCHIVE" > "$REL/current/SHA256SUMS"
run "$T" "$NOGH"
[[ $rc -ne 0 ]] && ok "exits $rc" || fail "exit 0 with a tampered archive"
[[ ! -e "$WORK/dest/cua-driver" ]] && ok "no driver extracted" || fail "driver extracted"
! grep -q "attestation verify" "$WORK/gh.log" && ok "refused before the provenance check" \
  || fail "gh log: $(cat "$WORK/gh.log")"
printf '#!/bin/sh\necho "cua-driver %s"\n' "$VERSION" > "$REL/pkg/cua-driver"
use_driver linux-x86_64

echo "# 3. gh on PATH that can verify bundles: used as before, no gh downloaded"
T=$(tree t3 real)
run "$T" "$WORK/pathgh:$NOGH"
[[ $rc -eq 0 ]] && ok "exits 0" || fail "exit $rc: $(cat "$WORK/err")"
[[ "$(cat "$WORK/curl.log")" == "$(driver_urls)" ]] && ok "no gh download, only the three release assets" \
  || fail "curl log: $(cat "$WORK/curl.log")"
grep -Eq "^$WORK/pathgh/gh\|token=[a-z]*\|attestation verify --help\$" "$WORK/gh.log" && \
  grep -Eq "$(verify_line "$WORK/pathgh/gh")" "$WORK/gh.log" && \
  [[ "$(wc -l < "$WORK/gh.log")" -eq 2 ]] && ok "PATH gh: capability probe, then the offline verify with no token" \
  || fail "gh log: $(cat "$WORK/gh.log")"
no_tmp_left && ok "nothing in RUNNER_TEMP" || fail "left in RUNNER_TEMP: $(ls -A "$WORK/rt")"

echo "# 3b. an old gh on PATH without gh attestation (Ubuntu's 2.45): the pinned gh is downloaded and does the check"
T=$(tree t3b fake)
: > "$WORK/oldgh.log"
run "$T" "$WORK/oldgh:$NOGH"
[[ $rc -eq 0 ]] && ok "exits 0" || fail "exit $rc: $(cat "$WORK/err")"
[[ "$(cat "$WORK/curl.log")" == "$(printf '%s\n' "$URL"; driver_urls)" ]] && ok "fetched the pinned gh, then the release" \
  || fail "curl log: $(cat "$WORK/curl.log")"
grep -Eq "$(verify_line "$WORK/rt/goat2-gh\.[^/]*/x/$GH_INNER")" "$WORK/gh.log" \
  && ok "the downloaded gh ran the offline verify" || fail "gh log: $(cat "$WORK/gh.log")"
[[ "$(grep -c 'attestation verify' "$WORK/oldgh.log")" -eq 1 ]] && grep -q 'attestation verify --help' "$WORK/oldgh.log" \
  && ok "the old gh was only probed, never trusted with the check" || fail "old gh log: $(cat "$WORK/oldgh.log")"
no_tmp_left && ok "temp dir removed" || fail "left in RUNNER_TEMP: $(ls -A "$WORK/rt")"

use_driver windows-x86_64

echo "# 3c. a gh on PATH that verifies bundles but has no --source-ref: the pinned gh does the check"
use_driver linux-x86_64
T=$(tree t3c fake)
run "$T" "$WORK/nosrcref:$NOGH"
[[ $rc -eq 0 ]] && ok "exits 0" || fail "exit $rc: $(cat "$WORK/err")"
[[ "$(cat "$WORK/curl.log")" == "$(printf '%s\n' "$URL"; driver_urls)" ]] && ok "fetched the pinned gh, then the release" \
  || fail "curl log: $(cat "$WORK/curl.log")"
grep -Eq "$(verify_line "$WORK/rt/goat2-gh\.[^/]*/x/$GH_INNER")" "$WORK/gh.log" \
  && ok "the downloaded gh ran the verify pinned to the tag ref" || fail "gh log: $(cat "$WORK/gh.log")"
grep -Eq "^$WORK/nosrcref/gh\|token=[a-z]*\|attestation verify --help\$" "$WORK/gh.log" \
  && [[ "$(grep -c "^$WORK/nosrcref/gh" "$WORK/gh.log")" -eq 1 ]] \
  && ok "the PATH gh without --source-ref was only probed" || fail "gh log: $(cat "$WORK/gh.log")"
use_driver windows-x86_64
WINPATH="$FAKEWIN/uname:$FAKEWIN/cygpath:$WORK/curlbin"

echo "# 4. Windows Git Bash (release run 48330109401): no gh, no unzip, no python3: both zips go through %SystemRoot%\\System32\\tar.exe"
T=$(tree t4 fakewin)
run "$T" "$WINPATH:$SYS_NOZIP" 'SYSTEMROOT=D:\WinRoot'
[[ $rc -eq 0 ]] && ok "exits 0" || fail "exit $rc: $(cat "$WORK/err")"
! grep -q "command not found" "$WORK/err" && ok "no 'command not found'" || fail "stderr: $(cat "$WORK/err")"
[[ "$(cat "$WORK/out")" == "$WORK/dest/cua-driver.exe" ]] && ok "prints the driver path (its --version matched)" \
  || fail "stdout: $(cat "$WORK/out")"
[[ "$(cat "$WORK/curl.log")" == "$(printf '%s\n' "https://github.com/cli/cli/releases/download/v2.106.1/$WIN_GH_ASSET"; driver_urls)" ]] \
  && ok "fetched the pinned Windows gh zip, then the release" || fail "curl log: $(cat "$WORK/curl.log")"
grep -Eq "$(verify_line "$WORK/rt/goat2-gh\.[^/]*/x/$WIN_GH_INNER")" "$WORK/gh.log" \
  && ok "gh.exe from the extracted zip ran attestation verify" || fail "gh log: $(cat "$WORK/gh.log")"
grep -Eq "^-xf WIN:$WORK/rt/goat2-gh\.[^ ]*/$WIN_GH_ASSET -C WIN:$WORK/rt/goat2-gh\.[^ ]*/x\$" "$WORK/wintar.log" \
  && grep -Fxq -- "-xf WIN:$DRIVER_ARCHIVE -C WIN:$WORK/dest" "$WORK/wintar.log" \
  && [[ "$(wc -l < "$WORK/wintar.log")" -eq 2 ]] && ok "tar.exe extracted both zips, given Windows paths" \
  || fail "tar.exe log: $(cat "$WORK/wintar.log")"
no_tmp_left && ok "temp dir removed" || fail "left in RUNNER_TEMP: $(ls -A "$WORK/rt")"

echo "# 4b. unzip on PATH still wins over tar.exe"
run "$T" "$WINPATH:$SYS" 'SYSTEMROOT=D:\WinRoot'
[[ $rc -eq 0 ]] && ok "exits 0" || fail "exit $rc: $(cat "$WORK/err")"
[[ ! -s "$WORK/wintar.log" && -x "$WORK/dest/cua-driver.exe" ]] && ok "extracted by unzip, tar.exe unused" \
  || fail "tar.exe log: $(cat "$WORK/wintar.log")"

echo "# 4c. no unzip, no tar.exe, no cygpath: PowerShell Expand-Archive, with ' in the path escaped"
T=$(tree t4c real)
RUN_DEST="$WORK/it's dest" run "$T" "$FAKEWIN/ps:$WORK/pathgh:$WORK/curlbin:$SYS_NOZIP"
[[ $rc -eq 0 ]] && ok "exits 0" || fail "exit $rc: $(cat "$WORK/err")"
[[ -f "$WORK/it's dest/cua-driver.exe" ]] && ok "driver extracted" || fail "no driver in $WORK/it's dest"
grep -Fq "Expand-Archive -Force -LiteralPath '$DRIVER_ARCHIVE' -DestinationPath '$WORK/it''s dest'" "$WORK/ps.log" \
  && ok "powershell.exe got Expand-Archive with '' escaping" || fail "ps log: $(cat "$WORK/ps.log")"

echo "# 4d. no unzip, no tar.exe, no powershell.exe: python3 -m zipfile"
run "$T" "$WORK/pathgh:$WORK/curlbin:$SYS_NOUNZIP"
[[ $rc -eq 0 ]] && ok "exits 0" || fail "exit $rc: $(cat "$WORK/err")"
[[ -f "$WORK/dest/cua-driver.exe" ]] && ok "driver extracted" || fail "no driver extracted"

echo "# 4e. no zip extractor at all: fails and names what it tried"
run "$T" "$WORK/pathgh:$WORK/curlbin:$SYS_NOZIP"
[[ $rc -ne 0 ]] && ok "exits $rc" || fail "exit 0 without any extractor"
grep -q "no zip extractor found" "$WORK/err" && grep -q "unzip (not on PATH)" "$WORK/err" \
  && grep -q "Windows bsdtar (/c/Windows/System32/tar.exe not found)" "$WORK/err" \
  && grep -q "powershell.exe (not on PATH)" "$WORK/err" && grep -q "python3 (not on PATH)" "$WORK/err" \
  && ok "error lists unzip, tar.exe, powershell.exe, python3" || fail "stderr: $(cat "$WORK/err")"
[[ ! -e "$WORK/dest/cua-driver.exe" ]] && ok "no driver extracted" || fail "driver extracted"

[[ $FAILS -eq 0 ]] && echo "all passed" || { echo "$FAILS failed"; exit 1; }
