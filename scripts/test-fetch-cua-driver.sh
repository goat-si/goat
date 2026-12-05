#!/usr/bin/env bash
# Harness for scripts/fetch-cua-driver.sh + scripts/release/ensure-gh.sh, offline: a fake gh (logs its argv, serves a
# fake driver archive for "release download", passes "attestation verify" unless told not to) and a fake curl that
# serves files from a temp dir. Copies of the scripts run in a scratch tree; only the copies' pinned driver sha256 and
# gh checksum line are rewritten to the fakes' hashes.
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

# System tools without gh or curl: every executable of the usual dirs except those two.
SYS="$WORK/sys"; mkdir -p "$SYS"
for d in /usr/local/bin /usr/bin /bin /usr/sbin /sbin; do
  [[ -d "$d" ]] || continue
  for f in "$d"/*; do
    n="${f##*/}"
    [[ "$n" == gh || "$n" == curl || -e "$SYS/$n" || ! -x "$f" ]] && continue
    ln -s "$f" "$SYS/$n"
  done
done

TAG="$(sed -n 's/^TAG="\(.*\)"$/\1/p' "$ROOT/scripts/fetch-cua-driver.sh")"
VERSION="$(sed -n 's/^VERSION="\(.*\)"$/\1/p' "$ROOT/scripts/fetch-cua-driver.sh")"
[[ -n "$TAG" && -n "$VERSION" ]] || { echo "cannot read TAG/VERSION from fetch-cua-driver.sh" >&2; exit 1; }
DRIVER_PLATFORM=linux-x86_64
DRIVER_ARCHIVE="cua-driver-rs-${VERSION}-${DRIVER_PLATFORM}-binary.tar.gz"

# Fake driver release: archive + SHA256SUMS that fake gh hands out.
REL="$WORK/release"; mkdir -p "$REL/pkg"
printf '#!/bin/sh\necho "cua-driver %s"\n' "$VERSION" > "$REL/pkg/cua-driver"
chmod +x "$REL/pkg/cua-driver"
tar czf "$REL/$DRIVER_ARCHIVE" -C "$REL/pkg" cua-driver
DRIVER_SHA="$(sha256sum "$REL/$DRIVER_ARCHIVE" | cut -d' ' -f1)"
echo "$DRIVER_SHA  $DRIVER_ARCHIVE" > "$REL/SHA256SUMS"

cat > "$WORK/fake-gh" <<EOF
#!/usr/bin/env bash
echo "\$0|token=\${GH_TOKEN:+set}|\$*" >> "$WORK/gh.log"
case "\$1 \${2:-}" in
  "--version ") echo "gh version 2.106.1 (fake)" ;;
  "release download") cp "$REL/$DRIVER_ARCHIVE" "$REL/SHA256SUMS" . ;;
  "attestation verify") exit "\${FAKE_ATTEST_RC:-0}" ;;
  *) echo "fake gh: unexpected \$*" >&2; exit 9 ;;
esac
EOF
chmod +x "$WORK/fake-gh"

# The pinned gh archive this host would download, rebuilt around the fake gh.
GH_SPEC="$(source "$ROOT/scripts/release/ensure-gh.sh" && _goat2_gh_asset)"
GH_ASSET="${GH_SPEC%% *}"; GH_INNER="${GH_SPEC#* }"
SERVE="$WORK/serve"; mkdir -p "$SERVE/tree/$(dirname "$GH_INNER")"
cp "$WORK/fake-gh" "$SERVE/tree/$GH_INNER"
case "$GH_ASSET" in
  *.zip) (cd "$SERVE/tree" && zip -qr "$SERVE/$GH_ASSET" .) ;;
  *) tar czf "$SERVE/$GH_ASSET" -C "$SERVE/tree" . ;;
esac
FAKE_GH_SHA="$(sha256sum "$SERVE/$GH_ASSET" | cut -d' ' -f1)"

mkdir -p "$WORK/curlbin"
cat > "$WORK/curlbin/curl" <<EOF
#!/usr/bin/env bash
out=""; url=""
while [[ \$# -gt 0 ]]; do
  case "\$1" in -o) out="\$2"; shift 2 ;; -*) shift ;; *) url="\$1"; shift ;; esac
done
echo "\$url" >> "$WORK/curl.log"
cp "$SERVE/\${url##*/}" "\$out"
EOF
chmod +x "$WORK/curlbin/curl"
mkdir -p "$WORK/pathgh"; cp "$WORK/fake-gh" "$WORK/pathgh/gh"

# tree <name> <checksum line mode: real|fake|missing>: a scratch copy of the two scripts.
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
    missing) awk -v a="$GH_ASSET" '$2 != a' "$ROOT/scripts/release/gh-checksums.txt" > "$t/scripts/release/gh-checksums.txt" ;;
  esac
  echo "$t"
}

# run <tree> <PATH> [extra env...]: runs the copied fetch script; stdout -> out, stderr -> err, status -> rc.
run() {
  local t="$1" p="$2"; shift 2
  : > "$WORK/gh.log"; : > "$WORK/curl.log"
  rm -rf "$WORK/rt" "$WORK/dest"; mkdir -p "$WORK/rt" "$WORK/home"
  rc=0
  env -i HOME="$WORK/home" PATH="$p" RUNNER_TEMP="$WORK/rt" GH_TOKEN=test-token-not-real "$@" \
    bash "$t/scripts/fetch-cua-driver.sh" --platform "$DRIVER_PLATFORM" "$WORK/dest" \
    > "$WORK/out" 2> "$WORK/err" || rc=$?
}
no_tmp_left() { [[ -z "$(ls -A "$WORK/rt")" ]]; }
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

echo "# 2. no gh on PATH, matching sha256: the downloaded gh runs both release download and attestation verify"
T=$(tree t2 fake)
run "$T" "$NOGH"
[[ $rc -eq 0 ]] && ok "exits 0" || fail "exit $rc: $(cat "$WORK/err")"
[[ "$(cat "$WORK/out")" == "$WORK/dest/cua-driver" ]] && ok "prints the driver path" || fail "stdout: $(cat "$WORK/out")"
DL_GH="^$WORK/rt/goat2-gh\.[^/]*/x/$GH_INNER\|token=set\|"
grep -Eq "$DL_GH--version\$" "$WORK/gh.log" && ok "downloaded gh version checked" || fail "no version check"
grep -Eq "${DL_GH}release download $TAG -R goat-si/goat-cu -p $DRIVER_ARCHIVE -p SHA256SUMS\$" "$WORK/gh.log" \
  && ok "downloaded gh ran release download (GH_TOKEN passed)" || fail "release download: $(cat "$WORK/gh.log")"
grep -Eq "${DL_GH}attestation verify $DRIVER_ARCHIVE -R goat-si/goat-cu --source-digest [0-9a-f]{40} --signer-workflow goat-si/goat-cu/.github/workflows/goat-ci.yml\$" "$WORK/gh.log" \
  && ok "downloaded gh ran attestation verify" || fail "attestation verify: $(cat "$WORK/gh.log")"
[[ "$(wc -l < "$WORK/gh.log")" -eq 3 ]] && ok "exactly those three gh calls" || fail "gh log: $(cat "$WORK/gh.log")"
no_tmp_left && ok "temp dir removed" || fail "left in RUNNER_TEMP: $(ls -A "$WORK/rt")"

echo "# 2b. downloaded gh: a failing attestation still fails the fetch"
run "$T" "$NOGH" FAKE_ATTEST_RC=1
[[ $rc -ne 0 ]] && ok "exits $rc" || fail "exit 0 with a failed attestation"
[[ ! -e "$WORK/dest/cua-driver" ]] && ok "no driver extracted" || fail "driver extracted"

echo "# 3. gh on PATH: used as before, nothing downloaded"
T=$(tree t3 real)
run "$T" "$WORK/pathgh:$NOGH"
[[ $rc -eq 0 ]] && ok "exits 0" || fail "exit $rc: $(cat "$WORK/err")"
[[ ! -s "$WORK/curl.log" ]] && ok "no download" || fail "curl ran: $(cat "$WORK/curl.log")"
grep -Eq "^$WORK/pathgh/gh\|token=set\|release download $TAG " "$WORK/gh.log" && \
  grep -Eq "^$WORK/pathgh/gh\|token=set\|attestation verify $DRIVER_ARCHIVE " "$WORK/gh.log" && \
  [[ "$(wc -l < "$WORK/gh.log")" -eq 2 ]] && ok "PATH gh ran release download + attestation verify only" \
  || fail "gh log: $(cat "$WORK/gh.log")"
no_tmp_left && ok "nothing in RUNNER_TEMP" || fail "left in RUNNER_TEMP: $(ls -A "$WORK/rt")"

[[ $FAILS -eq 0 ]] && echo "all passed" || { echo "$FAILS failed"; exit 1; }
