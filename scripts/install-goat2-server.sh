#!/bin/sh
# Headless GOAT 2 installer. Adapted from v1 scripts/install-goat-server.sh:1-20,64-179
# and scripts/install.sh:197-368 @ 916b5ccc1b2; checksum and immutable version handling differ.
set -eu
fail() { printf 'goat2 install: %s\n' "$*" >&2; exit 1; }
say() { printf '%s\n' "$*" >&2; }
archive='' binary='' sha='' join=''; base=${GOAT2_RELEASE_BASE_URL:-}; version=''
# Every piece a Linux or macOS server archive must hold, relative to its folder (scripts/release/release-types.ts
# requiredServerArchiveEntries; scripts/release/fetch-server-runtime.test.ts and server_archive.rs keep these equal).
# Linux ships no cua-driver files until a glibc 2.28 build exists (CUA_DRIVER_BUNDLE_PLATFORMS, server-archive-layout.ts).
linux_server_pieces='goat2-host goat2 goat2-acp-mcp-bridge goat2-screen-cell goat2-pen libonnxruntime.so LICENSE NOTICE runtime-manifest.json release-public-key.pem node/bin/node node/LICENSE hc herdr-core/LICENSE herdr-core/THIRD-PARTY-NOTICES speech-engine/contract.json speech-engine/libtranscribe.so'
darwin_server_pieces='goat2-host goat2 goat2-acp-mcp-bridge goat2-screen-cell goat2-pen LICENSE NOTICE runtime-manifest.json release-public-key.pem node/bin/node node/LICENSE hc herdr-core/LICENSE herdr-core/THIRD-PARTY-NOTICES speech-engine/contract.json speech-engine/libtranscribe.dylib'
repo=${GOAT2_RELEASE_REPO:-goat-si/goat2-releases}; channel=${GOAT2_RELEASE_CHANNEL:-stable}
prefix=$HOME/.local/share/goat2-host; data=$HOME/.goat2; service=1; unverified=0; preview=0
# Seconds a started host gets to answer goat2-host status; a reused keepalive adds its check interval.
start_timeout=60; keepalive_interval=30
while [ "$#" -gt 0 ]; do
 case $1 in
  --archive|--binary|--sha256|--base-url|--version|--repo|--channel|--data-dir|--prefix|--join|--start-timeout)
   [ "$#" -ge 2 ] || fail "$1 needs a value"
   case $1 in
    --archive) archive=$2;; --binary) binary=$2;; --sha256) sha=$2;; --base-url) base=$2;;
    --version) version=$2;; --repo) repo=$2;; --channel) channel=$2;;
    --data-dir) data=$2;; --prefix) prefix=$2;; --join) join=$2;; --start-timeout) start_timeout=$2;;
   esac; shift 2;;
  --no-service) service=0; shift;; --enable-service-preview) preview=1; shift;; --allow-unverified) unverified=1; shift;; --yes) shift;;
  --help|-h) say 'Options: [--archive FILE | --binary FILE | --base-url URL]; --repo OWNER/REPO; --channel stable|nightly; --sha256 HEX; --allow-unverified (binary only); --version V (default: the release for downloads, runtime-manifest.json for --archive, goat2-host version for --binary); --data-dir DIR; --prefix DIR; --no-service; --enable-service-preview; --start-timeout SECONDS (default 60); --join CODE; --yes'; exit 0;;
  *) fail "unknown option $1";;
 esac
done
[ -z "$archive" ] || [ -z "$binary" ] || fail 'choose either --archive or --binary'
case $start_timeout in ''|*[!0-9]*) fail "invalid --start-timeout '$start_timeout' (expected 1-3600 seconds)";; esac
if [ "$start_timeout" -lt 1 ] || [ "$start_timeout" -gt 3600 ]; then fail "invalid --start-timeout '$start_timeout' (expected 1-3600 seconds)"; fi
# A local file names its own version unless --version is given; downloads default to the latest release.
local_file=0; [ -z "$archive$binary" ] || local_file=1
[ "$local_file" = 1 ] || [ -n "$version" ] || version=latest
[ "$local_file" = 0 ] || [ "$version" != latest ] || version=''
case $channel in stable|nightly) ;; *) fail "invalid --channel '$channel' (expected stable or nightly)";; esac
case $repo in
 ''|/*|*/|*/*/*|*..*|*[!A-Za-z0-9._/-]*) fail "invalid --repo '$repo' (expected owner/repo)";;
 */*) ;;
 *) fail "invalid --repo '$repo' (expected owner/repo)";;
esac
case $(uname -s) in Linux) os=linux;; Darwin) os=darwin;; *) fail 'unsupported OS';; esac
case $(uname -m) in x86_64|amd64) arch=x64;; arm64|aarch64) arch=arm64;; *) fail 'unsupported architecture';; esac
if [ "$os" = darwin ] && [ "$arch" = x64 ]; then
 fail 'Intel (x86_64) Macs are not supported; GOAT 2 requires Apple Silicon (arm64)'
fi
if [ "$os" = linux ] && [ -z "$archive$binary" ]; then
 if ls /lib/ld-musl-*.so.1 >/dev/null 2>&1 && ! ls /lib64/ld-linux-*.so.* /lib/ld-linux-*.so.* /lib/*/ld-linux-*.so.* >/dev/null 2>&1; then
  fail 'musl-based Linux distros (e.g. Alpine) are not supported; GOAT 2 requires glibc >= 2.28'
 fi
fi
server_pieces=$linux_server_pieces
[ "$os" = darwin ] && server_pieces=$darwin_server_pieces
if command -v sha256sum >/dev/null 2>&1; then checksum() { sha256sum < "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then checksum() { shasum -a 256 < "$1" | cut -d ' ' -f 1; }
else fail 'sha256sum or shasum is required'; fi
sha512=''
if command -v sha512sum >/dev/null 2>&1; then sha512=sha512sum
elif command -v shasum >/dev/null 2>&1; then sha512='shasum -a 512'; fi
# On macOS /usr/bin/python3 is a stub that opens an install dialog until the developer tools are installed; never start it then.
python3_runs() {
 python3_path=$(command -v python3 2>/dev/null) || return 1
 python3_path=$(printf '%s' "$python3_path" | tr -s /)
 if [ "$python3_path" = /usr/bin/python3 ] && command -v xcode-select >/dev/null 2>&1; then
  developer_dir=$(xcode-select -p </dev/null 2>/dev/null) && [ -x "$developer_dir/usr/bin/python3" ] || return 1
 fi
 python3 -I -c 'import json' </dev/null >/dev/null 2>&1
}
# What reads the release JSON. macOS 13 and 14 have no jq, and their Perl has JSON::PP.
json_tool=''
if python3_runs; then json_tool=python3
elif command -v jq >/dev/null 2>&1; then json_tool=jq
elif perl -MJSON::PP -e 1 </dev/null >/dev/null 2>&1; then json_tool=perl; fi
# Strict URL validation and redirect SSRF guard (parity with scripts/install-goat2-server.ps1 and release_source.rs).
url_has_bad_chars() {
 case $1 in ''|*[[:space:]]*|*[[:cntrl:]]*) return 0;; *) return 1;; esac
}
extract_url_host() {
 _rest=${1#*://}
 _auth=${_rest%%[/?#]*}
 [ -n "$_auth" ] || return 1
 case $_auth in *@*|*\\*|*[!]A-Za-z0-9._:[-]* ) return 1;; esac
 case $_auth in
  \[*)
   case $_auth in
    \[*\]:*)
     _h=${_auth%%]:*}]
     _p=${_auth#*]:}
     case $_p in ''|*[!0-9]*|??????*) return 1;; esac;;
    \[*\])
     _h=$_auth;;
    *) return 1;;
   esac
   _inner=${_h#\[}; _inner=${_inner%\]}
   canonicalize_ipv6 "$_inner" >/dev/null || return 1
   printf '%s' "$_h";;
  *:*)
   _h=${_auth%%:*}
   _p=${_auth#*:}
   [ -n "$_h" ] || return 1
   case $_h in *\[*|*\]*) return 1;; esac
   case $_p in ''|*[!0-9]*|??????*) return 1;; esac
   validate_non_ipv6_host "$_h" || return 1
   printf '%s' "$_h";;
  *)
   case $_auth in *\[*|*\]*) return 1;; esac
   validate_non_ipv6_host "$_auth" || return 1
   printf '%s' "$_auth";;
 esac
}
# Reject non-canonical numeric/octal/hex/short IPv4 forms (e.g. 0, 0.0, 127.1, 0177.0.0.1,
# 2130706433, 0x7f000001, 0x7f.0.0.1). Real DNS TLDs never begin with a digit, so any host whose
# final label starts with a digit must be a strict 4-octet decimal IPv4 with no leading zeros.
validate_non_ipv6_host() {
 _vh=$(printf '%s' "$1" | tr 'A-Z' 'a-z')
 while [ "$_vh" != "${_vh%.}" ]; do _vh=${_vh%.}; done
 [ -n "$_vh" ] || return 1
 case $_vh in .*|*..*) return 1;; esac
 _last=${_vh##*.}
 case $_last in
  [0-9]*)
   awk -v h="$_vh" 'BEGIN {
    n = split(h, a, ".")
    if (n != 4) exit 1
    for (i = 1; i <= 4; i++) {
     if (a[i] !~ /^(0|[1-9][0-9]{0,2})$/ || a[i] + 0 > 255) exit 1
    }
    exit 0
   }' || return 1;;
 esac
 return 0
}
# Parse an RFC 4291 IPv6 literal (with :: compression and optional embedded canonical IPv4) and
# print its 8 canonical 16-bit integer hextets separated by spaces; exits non-zero if invalid.
canonicalize_ipv6() {
 awk -v s="$1" 'BEGIN {
  s = tolower(s)
  if (s == "" || s ~ /[^0-9a-f:.]/ || index(s, ":::") > 0) exit 1
  # Expand optional trailing dotted-decimal IPv4 into two hextets.
  if (index(s, ".") > 0) {
   idx = 0
   for (i = length(s); i >= 1; i--) {
    if (substr(s, i, 1) == ":") { idx = i; break }
   }
   if (idx == 0) exit 1
   v4 = substr(s, idx + 1)
   m = split(v4, o, ".")
   if (m != 4) exit 1
   for (i = 1; i <= 4; i++) {
    if (o[i] !~ /^(0|[1-9][0-9]{0,2})$/ || o[i] + 0 > 255) exit 1
   }
   hi = sprintf("%x", o[1] * 256 + o[2])
   lo = sprintf("%x", o[3] * 256 + o[4])
   s = substr(s, 1, idx) hi ":" lo
  }
  pos = index(s, "::")
  if (pos > 0) {
   left = substr(s, 1, pos - 1)
   right = substr(s, pos + 2)
   if (index(right, "::") > 0) exit 1
   ln = (left == "") ? 0 : split(left, L, ":")
   rn = (right == "") ? 0 : split(right, R, ":")
   if (ln + rn >= 8) exit 1
   z = 8 - ln - rn
   k = 0
   for (i = 1; i <= ln; i++) H[++k] = L[i]
   for (i = 1; i <= z; i++) H[++k] = "0"
   for (i = 1; i <= rn; i++) H[++k] = R[i]
  } else {
   k = split(s, H, ":")
   if (k != 8) exit 1
  }
  out = ""
  for (i = 1; i <= 8; i++) {
   if (H[i] !~ /^[0-9a-f]{1,4}$/) exit 1
   val = 0
   for (j = 1; j <= length(H[i]); j++) {
    c = substr(H[i], j, 1)
    val = val * 16 + index("0123456789abcdef", c) - 1
   }
   out = (i == 1) ? val : (out " " val)
  }
  print out
 }'
}
is_local_host() {
 _lh=$(printf '%s' "$1" | tr 'A-Z' 'a-z')
 case $_lh in
  \[*\])
   _inner=${_lh#\[}; _inner=${_inner%\]}
   _hextets=$(canonicalize_ipv6 "$_inner") || return 0
   awk -v h="$_hextets" 'BEGIN {
    if (split(h, x, " ") != 8) exit 0
    z5 = (x[1] == 0 && x[2] == 0 && x[3] == 0 && x[4] == 0 && x[5] == 0)
    # :: (unspecified) or ::1 (loopback) or deprecated ::127.0.0.0/8
    if (z5 && x[6] == 0) {
     if (x[7] == 0 && (x[8] == 0 || x[8] == 1)) exit 0
     if (int(x[7] / 256) == 127) exit 0
    }
    # ::ffff:0:0/96 IPv4-mapped loopback (127.0.0.0/8) or unspecified (0.0.0.0)
    if (z5 && x[6] == 65535) {
     if (int(x[7] / 256) == 127) exit 0
     if (x[7] == 0 && x[8] == 0) exit 0
    }
    exit 1
   }'
   return $?;;
 esac
 while [ "$_lh" != "${_lh%.}" ]; do _lh=${_lh%.}; done
 case $_lh in
  localhost|*.localhost|127.*|0.0.0.0) return 0;;
  *) return 1;;
 esac
}
is_file_test_url() {
 ! url_has_bad_chars "$1" || return 1
 case $1 in
  file:///*) [ -n "${GOAT2_RELEASE_FEED_BASE_URL:-}${GOAT2_GITHUB_API_BASE:-}" ];;
  *) return 1;;
 esac
}
validate_download_url() {
 _u=$1
 _o=${2:-$1}
 ! url_has_bad_chars "$_u" || fail "unsafe download URL: $_u"
 ! url_has_bad_chars "$_o" || fail "unsafe download URL: $_o"
 case $_u in
  file://*)
   case $_o in
    file://*) is_file_test_url "$_o" && is_file_test_url "$_u" && return 0;;
   esac
   fail "refusing non-HTTPS download URL: $_u";;
 esac
 case $_o in file://*) fail "unsafe download URL: $_u";; esac
 case $_o in
  https://*) _os=https;;
  http://*) _os=http;;
  *) fail "unsafe or non-HTTPS download URL: $_o";;
 esac
 case $_u in
  https://*) _us=https;;
  http://*) _us=http;;
  *) fail "unsafe or non-HTTPS download URL: $_u";;
 esac
 _oh=$(extract_url_host "$_o") || fail "unsafe download URL: $_o"
 _uh=$(extract_url_host "$_u") || fail "unsafe download URL: $_u"
 if is_local_host "$_oh"; then
  if [ "$_us" = https ] || { [ "$_us" = http ] && is_local_host "$_uh"; }; then
   return 0
  fi
  fail "unsafe or non-HTTPS download URL: $_u"
 fi
 if [ "$_os" = https ] && [ "$_us" = https ] && ! is_local_host "$_uh"; then
  return 0
 fi
 fail "unsafe or non-HTTPS download URL: $_u"
}
resolve_redirect_url() {
 _cur=$1
 _loc=$(printf '%s' "$2" | tr -d '\r' | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
 [ -n "$_loc" ] || return 1
 case $_loc in
  *://*) printf '%s' "$_loc";;
  //*) printf '%s:%s' "${_cur%%://*}" "$_loc";;
  /*)
   _rest=${_cur#*://}
   printf '%s://%s%s' "${_cur%%://*}" "${_rest%%[/?#]*}" "$_loc";;
  *)
   _base_no_q=${_cur%%[?#]*}
   _after_scheme=${_base_no_q#*://}
   case $_after_scheme in
    */*) printf '%s/%s' "${_base_no_q%/*}" "$_loc";;
    *) printf '%s/%s' "$_base_no_q" "$_loc";;
   esac;;
 esac
}
last_http_status() {
 awk '{ sub(/\r$/, "") } $1 ~ /^HTTP\// { s=$2 } END { print s }' "$1" 2>/dev/null || :
}
last_http_location() {
 awk '
  { sub(/\r$/, "") }
  $1 ~ /^HTTP\// { loc="" }
  tolower($1) == "location:" { sub(/^[^:]*:[[:space:]]*/, ""); loc=$0 }
  END { print loc }
 ' "$1" 2>/dev/null || :
}
fetch() {
 _cur=$1; _out=$2; _origin=${3:-$1}
 validate_download_url "$_cur" "$_origin"
 case $_cur in
  file://*)
   if command -v curl >/dev/null 2>&1; then
    curl -fsS --proto '=file' --proto-redir '=file' --max-redirs 0 "$_cur" -o "$_out"
   else
    cp "${_cur#file://}" "$_out"
   fi
   return $?;;
 esac
 _hdr=$work/.fetch-headers
 _hop=0
 while [ "$_hop" -le 5 ]; do
  validate_download_url "$_cur" "$_origin"
  : > "$_hdr"
  _rc=0
  if command -v curl >/dev/null 2>&1; then
   case $_cur in
    https://*) curl -fsS --proto '=https' --proto-redir '=https' --tlsv1.2 --max-redirs 0 -D "$_hdr" "$_cur" -o "$_out" || _rc=$?;;
    *) curl -fsS --proto '=http' --proto-redir '=https' --tlsv1.2 --max-redirs 0 -D "$_hdr" "$_cur" -o "$_out" || _rc=$?;;
   esac
  elif command -v wget >/dev/null 2>&1; then
   case $_cur in
    https://*) wget -q --https-only --max-redirect=0 -S "$_cur" -O "$_out" 2>"$_hdr" || _rc=$?;;
    *) wget -q --max-redirect=0 -S "$_cur" -O "$_out" 2>"$_hdr" || _rc=$?;;
   esac
  else
   fail 'curl or wget is required'
  fi
  _st=$(last_http_status "$_hdr")
  case $_st in
   301|302|303|307|308)
    _loc=$(last_http_location "$_hdr")
    [ -n "$_loc" ] || return 1
    _next=$(resolve_redirect_url "$_cur" "$_loc") || return 1
    validate_download_url "$_next" "$_origin"
    _cur=$_next
    _hop=$((_hop + 1))
    continue;;
  esac
  return "$_rc"
 done
 fail "too many redirects downloading $_origin"
}
fetch_sums() {
 _origin=${3:-$1}
 fetch "$1" "$work/SHA256SUMS" "$_origin" || fail 'checksum download failed'
 fetch "$2" "$work/SHA256SUMS.sig" "$_origin" || fail 'SHA256SUMS.sig download failed'
}
# Trust only the installer pin (apps/desktop/resources/release-public-key.pem).
# Verify the exact bytes we will parse, even when the manifest is beside a local archive.
verify_sums() {
 [ -f "$1.sig" ] || fail 'SHA256SUMS.sig is missing'
 cat < "$1" > "$work/manifest" || fail 'cannot read SHA256SUMS'
 cat > "$work/key.pem" <<'KEY'
-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAFLzv+wXrvx+EKAmcbKvFchCHrDM3iIkFmxHE0Nhud38=
-----END PUBLIC KEY-----
KEY
 # A 64-byte RFC 8032 signature has exactly 88 base64 characters. Round-trip
 # the encoding because openssl base64 can silently skip malformed input.
 LC_ALL=C tr -d ' \t\r\n' < "$1.sig" > "$work/encoded"
 [ "$(wc -c < "$work/encoded")" -eq 88 ] || fail 'invalid SHA256SUMS.sig'
 if openssl version 2>/dev/null | grep -Eq '^OpenSSL ([3-9]|[1-9][0-9])\.'; then
  openssl base64 -d -A -in "$work/encoded" -out "$work/signature" || fail 'invalid SHA256SUMS.sig'
  [ "$(wc -c < "$work/signature")" -eq 64 ] || fail 'invalid SHA256SUMS.sig'
  openssl base64 -A -in "$work/signature" | cmp -s - "$work/encoded" || fail 'invalid SHA256SUMS.sig'
  openssl pkeyutl -verify -rawin -pubin -inkey "$work/key.pem" -sigfile "$work/signature" \
   -in "$work/manifest" >/dev/null || fail 'SHA256SUMS signature verification failed'
  return 0
 fi
 # LibreSSL (macOS) and OpenSSL 1 cannot check Ed25519. Only exit 0 together with the printed word is a verified
 # signature, and 3 or 4 is a refusal; a Python that gives any other answer did not check it, so Perl has to.
 checked=2
 if python3_runs; then
  checked=0
  python3 -I - "$work" > "$work/verdict" 2>/dev/null <<'PYTHON' || checked=$?
import base64, pathlib, sys
try:
 from cryptography.exceptions import InvalidSignature
 from cryptography.hazmat.backends import default_backend
 from cryptography.hazmat.primitives.serialization import load_pem_public_key
except BaseException: sys.exit(2)
root = pathlib.Path(sys.argv[1])
try:
 encoded = (root / "encoded").read_bytes()
 signature = base64.b64decode(encoded, validate=True)
 if len(signature) != 64 or base64.b64encode(signature) != encoded: sys.exit(3)
except Exception: sys.exit(3)
try:
 # cryptography before 3.1 requires the backend argument.
 key = load_pem_public_key((root / "key.pem").read_bytes(), default_backend())
 key.verify(signature, (root / "manifest").read_bytes())
except InvalidSignature: sys.exit(4)
except BaseException: sys.exit(2)
print("verified")
PYTHON
  case $checked in
   0) [ "$(cat "$work/verdict")" = verified ] || checked=2;;
   3|4) ;;
   *) checked=2;;
  esac
 fi
 if [ "$checked" -eq 2 ] && command -v perl >/dev/null 2>&1; then
  checked=0
  PERL5OPT='' PERL5LIB='' PERL_USE_UNSAFE_INC='' PERL_UNICODE=0 PERLIO='' perl - "$work" "$sha512" > "$work/verdict" 2>/dev/null <<'PERL' || checked=$?
use strict;
# Ed25519 verification (RFC 8032 section 5.1.7) with core Perl 5 and 64-bit integers. install-goat2-server.sh and the
# Pen 2 install.sh hold the same text (scripts/release/installer-ed25519.test.ts). Arguments: the folder with key.pem,
# encoded (the base64 signature) and manifest (the signed bytes), then the SHA-512 command.
# Prints "verified" and exits 0 only for a valid signature; 2: cannot run here; 3: malformed signature; else refused.
my ($dir, $sha512) = @ARGV;
exit 2 unless ~0 == 18446744073709551615 && $sha512;
chdir $dir or exit 4;
sub slurp {
  open my $in, '<', $_[0] or exit 4;
  binmode $in; local $/;
  my $data = <$in>;
  defined $data && close $in or exit 4;
  return $data;
}
# Canonical base64 only: the unused low bits of the last character must be zero.
sub unbase64 {
  my ($text) = $_[0] =~ m{\A([A-Za-z0-9+/]+)={0,2}\z} or return;
  return if length($_[0]) % 4;
  my $all = join '', 'A' .. 'Z', 'a' .. 'z', 0 .. 9, '+', '/';
  my $bits = join '', map { sprintf '%06b', index $all, $_ } split //, $text;
  my $size = 8 * int(length($bits) / 8);
  return if substr($bits, $size) =~ /1/;
  return pack 'B*', substr $bits, 0, $size;
}
# A field element (mod p = 2^255 - 19) is 15 limbs of 17 bits, lowest first. carry leaves limb 0 at most 131090 and the
# others at most 131071, so a sum of products stays below 2^43 and every value is an exact, non-negative integer.
sub carry {
  my ($r) = @_;
  for (1, 2) {
    my $c = 0;
    for my $limb (@$r) { $limb += $c; $c = $limb >> 17; $limb &= 131071 }
    $r->[0] += 19 * $c;
  }
  return $r;
}
sub plus { my ($f, $g) = @_; return carry([map { $f->[$_] + $g->[$_] } 0 .. 14]) }
# 2p is added first, so no limb goes below zero.
sub minus { my ($f, $g) = @_; return carry([map { $f->[$_] + ($_ ? 262142 : 262106) - $g->[$_] } 0 .. 14]) }
sub mul {
  my ($f, $g) = @_;
  my @r = (0) x 29;
  for my $i (0 .. 14) { my $x = $f->[$i]; $r[$i + $_] += $x * $g->[$_] for 0 .. 14 }
  $r[$_] += 19 * $r[$_ + 15] for 0 .. 13;
  $#r = 14;
  return carry(\@r);
}
# The 32 bytes of an element, fully reduced, with a sign bit on top; and back (the top bit is ignored).
sub encode {
  my ($f, $sign) = @_;
  my @r = @$f;
  my $c = 19;
  $c = ($_ + $c) >> 17 for @r;
  $c *= 19;
  for my $limb (@r) { $limb += $c; $c = $limb >> 17; $limb &= 131071 }
  return pack 'b256', join('', map { scalar reverse sprintf '%017b', $_ } @r) . $sign;
}
sub element {
  my $bits = unpack 'b256', $_[0];
  return [map { oct '0b' . reverse substr $bits, 17 * $_, 17 } 0 .. 14];
}
my $one = [1, (0) x 14];
my $zero = [(0) x 15];
sub power {
  my ($f, $bits) = @_;
  my $r = $one;
  for my $bit (split //, $bits) { $r = mul($r, $r); $r = mul($r, $f) if $bit }
  return $r;
}
my $d = element(pack 'H*', 'a3785913ca4deb75abd841414d0a700098e879777940c78c73fe6f2bee6c0352');
my $d2 = plus($d, $d);
my $root = element(pack 'H*', 'b0a00e4a271beec478e42fad0618432fa7d7fb3d99004d2b0bdfc14f8024832b');
# Extended coordinates (X, Y, Z, T). This addition is complete, so it doubles points too.
sub add {
  my ($p, $q) = @_;
  my $a = mul(minus($p->[1], $p->[0]), minus($q->[1], $q->[0]));
  my $b = mul(plus($p->[1], $p->[0]), plus($q->[1], $q->[0]));
  my $c = mul(mul($p->[3], $d2), $q->[3]);
  my $z = mul(plus($p->[2], $p->[2]), $q->[2]);
  my ($e, $f, $g, $h) = (minus($b, $a), minus($z, $c), plus($z, $c), plus($b, $a));
  return [mul($e, $f), mul($g, $h), mul($f, $g), mul($e, $h)];
}
# The point of a 32-byte encoding, or nothing when it is not the canonical encoding of a point on the curve.
sub point {
  my ($bytes) = @_;
  return unless length $bytes == 32;
  my $sign = ord(substr $bytes, 31) >> 7;
  my $y = element($bytes);
  return unless encode($y, $sign) eq $bytes;
  my $y2 = mul($y, $y);
  my ($u, $v) = (minus($y2, $one), plus(mul($d, $y2), $one));
  my $v3 = mul(mul($v, $v), $v);
  my $x = mul(mul($u, $v3), power(mul($u, mul(mul($v3, $v3), $v)), '1' x 250 . '01'));
  my $check = encode(mul($v, mul($x, $x)), 0);
  if ($check ne encode($u, 0)) {
    return unless $check eq encode(minus($zero, $u), 0);
    $x = mul($x, $root);
  }
  my $low = encode($x, 0);
  return if $sign && $low !~ /[^\0]/;
  $x = minus($zero, $x) if (ord($low) & 1) != $sign;
  return [$x, $y, $one, mul($x, $y)];
}
my $signature = unbase64(slurp('encoded'));
exit 3 unless defined $signature && length $signature == 64;
my ($r, $s) = (substr($signature, 0, 32), substr($signature, 32));
# S must be below the group order, or a second signature could be made from a valid one.
exit 4 unless reverse($s) . '' lt pack 'H*', '1000000000000000000000000000000014def9dea2f79cd65812631a5cf5d3ed';
my ($pem) = slurp('key.pem') =~ /\A-----BEGIN PUBLIC KEY-----\n([A-Za-z0-9+\/=]+)\n-----END PUBLIC KEY-----\n\z/ or exit 4;
my $der = unbase64($pem);
exit 4 unless defined $der && length $der == 44 && substr($der, 0, 12) eq pack 'H*', '302a300506032b6570032100';
my $key = substr $der, 12;
my $public = point($key) or exit 4;
open my $out, '>', 'challenge' or exit 4;
binmode $out;
print {$out} $r, $key, slurp('manifest') or exit 4;
close $out or exit 4;
# A failed or empty hash would make k = 0, which anyone can sign for: demand the whole input and a whole digest.
exit 4 unless -s 'challenge' == 64 + length slurp('manifest');
$SIG{CHLD} = 'DEFAULT';
my $line = readpipe "$sha512 < challenge";
exit 4 unless $? == 0 && $line =~ /\A([0-9a-f]{128})\s/;
my $hash = pack 'H*', $1;
# [S]B - [k]A must encode to exactly R, which also refuses an R that is not canonical or not on the curve.
my $base = point(pack 'H*', '58' . '66' x 31) or exit 4;
my $minus = [minus($zero, $public->[0]), $public->[1], $one, minus($zero, $public->[3])];
my @table = (undef, $base, $minus, add($base, $minus));
my @s = split //, reverse unpack 'b512', $s . "\0" x 32;
my @k = split //, reverse unpack 'b512', $hash;
my $sum = [$zero, $one, $one, $zero];
for my $i (0 .. 511) {
  $sum = add($sum, $sum);
  my $pick = $s[$i] + 2 * $k[$i];
  $sum = add($sum, $table[$pick]) if $pick;
}
my $inverse = power($sum->[2], '1' x 250 . '01011');
my $sign = ord(encode(mul($sum->[0], $inverse), 0)) & 1;
exit 4 unless encode(mul($sum->[1], $inverse), $sign) eq $r;
print "verified\n";
exit 0;
PERL
 fi
 case $checked in
  0) [ "$(cat "$work/verdict")" = verified ] || fail 'SHA256SUMS signature verification failed';;
  2) fail 'SHA256SUMS verification requires OpenSSL 3+, Python 3 with the cryptography package, or 64-bit Perl 5';;
  3) fail 'invalid SHA256SUMS.sig';;
  *) fail 'SHA256SUMS signature verification failed';;
 esac
}
valid_checksum() {
 [ "$(printf '%s' "$1" | wc -c | tr -d ' ')" -eq 64 ] || fail 'invalid SHA256'
 case $1 in *[!0-9a-fA-F]*) fail 'invalid SHA256';; esac
}
# Set sha to the one checksum the verified manifest gives for a file name; a caller's --sha256 must agree with it.
signed_checksum() {
 signed_sha=$(awk -v name="$1" '{ n=$2; sub(/^\*/, "", n); if (n==name) { count++; hash=$1 } } END { if (count==1) print hash }' "$work/manifest")
 [ -n "$signed_sha" ] || fail "missing or duplicate checksum for $1"
 valid_checksum "$signed_sha"
 [ -z "$sha" ] || [ "$(printf '%s' "$sha" | tr 'A-F' 'a-f')" = "$(printf '%s' "$signed_sha" | tr 'A-F' 'a-f')" ] || fail 'checksum mismatch with SHA256SUMS'
 sha=$signed_sha
}
# Every download goes through here: the archive is requested only after its signed checksum is known.
# Arguments: asset name, asset URL, SHA256SUMS URL, SHA256SUMS.sig URL, [origin URL].
download_release() {
 _dl_origin=${5:-$2}
 fetch_sums "$3" "$4" "$_dl_origin"
 verify_sums "$work/SHA256SUMS"
 signed_checksum "$1"
 fetch "$2" "$work/download/$1" "$_dl_origin" || fail 'archive download failed'
 archive=$work/download/$1
}
fetch_release_metadata() {
 headers=$work/release-headers
 payload=$work/release.json
 _cur=$1
 _origin=$1
 validate_download_url "$_cur" "$_origin"
 case $_cur in
  file://*) fetch "$_cur" "$payload" "$_origin" || fail "could not fetch release metadata for $version"; return 0;;
 esac
 _hop=0
 while [ "$_hop" -le 5 ]; do
  validate_download_url "$_cur" "$_origin"
  : > "$headers"
  downloaded=0
  if command -v curl >/dev/null 2>&1; then
   # Preserve the GitHub error body and check the response status below.
   case $_cur in
    https://*) curl -sS --proto '=https' --proto-redir '=https' --tlsv1.2 --max-redirs 0 -D "$headers" "$_cur" -o "$payload" && downloaded=1;;
    *) curl -sS --proto '=http' --proto-redir '=https' --tlsv1.2 --max-redirs 0 -D "$headers" "$_cur" -o "$payload" && downloaded=1;;
   esac
  elif command -v wget >/dev/null 2>&1; then
   if wget --help 2>&1 | grep -q -- '--content-on-error'; then
    case $_cur in
     https://*) wget --https-only --max-redirect=0 --content-on-error -S "$_cur" -O "$payload" 2>"$headers" && downloaded=1 || :;;
     *) wget --max-redirect=0 --content-on-error -S "$_cur" -O "$payload" 2>"$headers" && downloaded=1 || :;;
    esac
   else
    case $_cur in
     https://*) wget --https-only --max-redirect=0 -S "$_cur" -O "$payload" 2>"$headers" && downloaded=1 || :;;
     *) wget --max-redirect=0 -S "$_cur" -O "$payload" 2>"$headers" && downloaded=1 || :;;
    esac
   fi
  else
   fail 'curl or wget is required'
  fi
  _st=$(last_http_status "$headers")
  case $_st in
   301|302|303|307|308)
    _loc=$(last_http_location "$headers")
    if [ -n "$_loc" ]; then
     _next=$(resolve_redirect_url "$_cur" "$_loc") || fail "could not fetch release metadata for $version"
     validate_download_url "$_next" "$_origin"
     _cur=$_next
     _hop=$((_hop + 1))
     continue
    fi;;
  esac
  break
 done
 [ "$_hop" -le 5 ] || fail "too many redirects downloading $_origin"
 # Both downloaders may record more than one response (e.g. a proxy or redirect).
 response=$(awk '
  { sub(/\r$/, "") }
  $1 ~ /^HTTP\// { status=$2; limited=0 }
  tolower($1) == "x-ratelimit-remaining:" && $2 == "0" { limited=1 }
  tolower($1) == "retry-after:" { limited=1 }
  END { if (status == 403 && limited) print "limited"; else print status }
 ' "$headers" 2>/dev/null || :)
 case $response in
  2[0-9][0-9]) [ "$downloaded" = 0 ] || return 0;;
  429) response=limited;;
  403)
   if [ -f "$payload" ] && LC_ALL=C grep -iq 'secondary rate limit' "$payload"; then
    response=limited
   fi;;
 esac
 [ "$response" != limited ] || fail "GitHub API rate limit while looking up $version. Retry after the limit resets, or download that release's server archive, SHA256SUMS and SHA256SUMS.sig together and rerun with --archive FILE."
 fail "could not fetch release metadata for $version"
}
# Report an unpublished Stable channel only on HTTP 404, including after redirects.
fetch_stable_feed() {
 _cur=$1; _out=$2; _origin=$1
 validate_download_url "$_cur" "$_origin"
 case $_cur in
  file://*) fetch "$_cur" "$_out" "$_origin"; return $?;;
 esac
 _hdr=$work/stable-feed-headers
 _hop=0
 status=''
 while [ "$_hop" -le 5 ]; do
  validate_download_url "$_cur" "$_origin"
  : > "$_hdr"
  _rc=0
  if command -v curl >/dev/null 2>&1; then
   case $_cur in
    https://*) status=$(curl -fsS --proto '=https' --proto-redir '=https' --tlsv1.2 --max-redirs 0 -D "$_hdr" -w '%{http_code}' "$_cur" -o "$_out") || _rc=$?;;
    *) status=$(curl -fsS --proto '=http' --proto-redir '=https' --tlsv1.2 --max-redirs 0 -D "$_hdr" -w '%{http_code}' "$_cur" -o "$_out") || _rc=$?;;
   esac
  elif command -v wget >/dev/null 2>&1; then
   case $_cur in
    https://*) wget --https-only --max-redirect=0 -S "$_cur" -O "$_out" 2>"$_hdr" || _rc=$?;;
    *) wget --max-redirect=0 -S "$_cur" -O "$_out" 2>"$_hdr" || _rc=$?;;
   esac
   status=$(last_http_status "$_hdr")
  else
   fail 'curl or wget is required'
  fi
  _hst=$(last_http_status "$_hdr")
  [ -z "$_hst" ] || status=$_hst
  case $status in
   301|302|303|307|308)
    _loc=$(last_http_location "$_hdr")
    [ -n "$_loc" ] || return 1
    _next=$(resolve_redirect_url "$_cur" "$_loc") || return 1
    validate_download_url "$_next" "$_origin"
    _cur=$_next
    _hop=$((_hop + 1))
    continue;;
  esac
  if [ "$_rc" -eq 0 ]; then return 0; fi
  if [ "$status" = 404 ]; then fail 'no Stable host release is available yet; retry with --channel nightly'; fi
  return 1
 done
 fail "too many redirects downloading $_origin"
}
# Private staging is on the same filesystem as the final versions for atomic rename.
mkdir -p "$prefix/versions"
work=$(mktemp -d "$prefix/versions/.install.XXXXXXXX") || fail 'cannot create staging directory'
trap '[ -z "${link:-}" ] || rm -f "$link"; rm -rf "$work"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP
validate_asset_name() {
 case $1 in ''|.|..|*/*|*\\*|*..*|*[!A-Za-z0-9._-]*) fail "unsafe asset name: $1";; esac
}
# The same answers and exit codes as the python3 and jq readers below: 2 for bad JSON, 3 for a missing platform.
perl_json() {
 PERL5OPT='' PERL5LIB='' PERL_USE_UNSAFE_INC='' PERL_UNICODE=0 PERLIO='' perl -MJSON::PP -e '
use strict;
my ($mode, @arg) = @ARGV;
my $in = do { local $/; <STDIN> };
my $d = eval { decode_json($in) };
exit 2 unless ref $d eq "HASH";
# Non-empty JSON strings on one line; a number would be encoded without quotes.
sub text { return !grep { !defined $_ || ref $_ || encode_json([$_]) !~ /\A\["/ || !length $_ || /[\n\r\t]/ } @_ }
my @out;
if ($mode eq "feed") {
 exit 2 unless text($d->{tag}, $d->{sha256sumsUrl}) && ref $d->{archives} eq "HASH";
 my $entry = $d->{archives}{$arg[0]};
 exit 3 unless ref $entry eq "HASH";
 @out = ($d->{tag}, $entry->{fileName}, $entry->{url}, $d->{sha256sumsUrl});
} elsif ($mode eq "assets") {
 exit 2 unless ref $d->{assets} eq "ARRAY";
 my (@archive, @sums, @sig);
 for my $asset (@{$d->{assets}}) {
  next unless ref $asset eq "HASH";
  my ($name, $url) = ($asset->{name}, $asset->{browser_download_url});
  next if grep { !defined $_ || ref $_ } $name, $url;
  if ($name =~ /\Agoat2-host-(?:.*-)?\Q$arg[0]-$arg[1]\E\.tar\.gz\z/s) { push @archive, [$name, $url] }
  elsif ($name eq "SHA256SUMS") { push @sums, $url }
  elsif ($name eq "SHA256SUMS.sig") { push @sig, $url }
 }
 exit 3 unless @archive;
 exit 2 unless @archive == 1 && @sums == 1 && @sig == 1;
 @out = (@{$archive[0]}, @sums, @sig);
} elsif ($mode eq "version") {
 @out = ($d->{version});
} else {
 my $running = $d->{running};
 exit 1 unless JSON::PP::is_bool($running);
 if ($running && $arg[0] eq "service") {
  my $server = $d->{server};
  exit 1 unless ref $server eq "HASH" && text($server->{owner}) && $server->{owner} eq "service";
 }
 @out = ($running ? "running" : "stopped");
}
exit 2 unless text(@out);
print "$_\n" for @out;
' "$@"
}
parse_host_feed() {
 if [ "$json_tool" = python3 ]; then
  python3 -I -c 'import json,sys
key=sys.argv[1]
try:
 d=json.load(sys.stdin)
 tag=d.get("tag"); sums=d.get("sha256sumsUrl"); archs=d.get("archives")
 assert isinstance(tag,str) and tag and isinstance(sums,str) and sums and isinstance(archs,dict)
except Exception: sys.exit(2)
entry=archs.get(key)
if not isinstance(entry,dict): sys.exit(3)
fname=entry.get("fileName"); url=entry.get("url")
if not isinstance(fname,str) or not fname or not isinstance(url,str) or not url: sys.exit(2)
for v in (tag,fname,url,sums):
 if any(c in v for c in ("\n","\r","\t")): sys.exit(2)
print(tag); print(fname); print(url); print(sums)' "$1"
 elif [ "$json_tool" = jq ]; then
  out=$(jq -er --arg key "$1" '
   if (.tag|type)!="string" or (.sha256sumsUrl|type)!="string" or (.archives|type)!="object" then error("bad")
   elif (.archives[$key]|type)!="object" then "MISSING_PLATFORM"
   elif (.archives[$key].fileName|type)!="string" or (.archives[$key].url|type)!="string" then error("bad")
   else .tag, .archives[$key].fileName, .archives[$key].url, .sha256sumsUrl end') || return 2
  [ "$out" = MISSING_PLATFORM ] && return 3
  printf '%s\n' "$out"
 elif [ "$json_tool" = perl ]; then perl_json feed "$1"
 else fail 'python3, jq or Perl JSON::PP is required to parse release feed JSON'; fi
}
parse_release_assets() {
 if [ "$json_tool" = python3 ]; then
  python3 -I -c 'import fnmatch,json,sys
os_name,arch_name=sys.argv[1],sys.argv[2]
exact=f"goat2-host-{os_name}-{arch_name}.tar.gz"
pat=f"goat2-host-*-{os_name}-{arch_name}.tar.gz"
try:
 d=json.load(sys.stdin); assets=d.get("assets"); assert isinstance(assets,list)
except Exception: sys.exit(2)
matched=[]; sums=[]; sigs=[]
for a in assets:
 if not isinstance(a,dict): continue
 n=a.get("name"); u=a.get("browser_download_url")
 if not isinstance(n,str) or not isinstance(u,str): continue
 if n == exact or fnmatch.fnmatchcase(n, pat): matched.append((n,u))
 elif n == "SHA256SUMS": sums.append(u)
 elif n == "SHA256SUMS.sig": sigs.append(u)
if len(matched) == 0: sys.exit(3)
if len(matched) != 1 or len(sums) != 1 or len(sigs) != 1: sys.exit(2)
for v in (matched[0][0],matched[0][1],sums[0],sigs[0]):
 if any(c in v for c in ("\n","\r","\t")): sys.exit(2)
print(matched[0][0]); print(matched[0][1]); print(sums[0]); print(sigs[0])' "$1" "$2"
 elif [ "$json_tool" = jq ]; then
  out=$(jq -er --arg exact "goat2-host-$1-$2.tar.gz" --arg suffix "-$1-$2.tar.gz" '
   if (.assets|type)!="array" then error("bad")
   else
    ([.assets[] | select((.name|type)=="string" and (.browser_download_url|type)=="string" and (.name==$exact or ((.name|startswith("goat2-host-")) and (.name|endswith($suffix)))))]) as $m |
    ([.assets[] | select(.name=="SHA256SUMS" and (.browser_download_url|type)=="string")]) as $s |
    ([.assets[] | select(.name=="SHA256SUMS.sig" and (.browser_download_url|type)=="string")]) as $sig |
    if ($m|length)==0 then "MISSING_PLATFORM"
    elif ($m|length)!=1 or ($s|length)!=1 or ($sig|length)!=1 then error("bad")
    else $m[0].name, $m[0].browser_download_url, $s[0].browser_download_url, $sig[0].browser_download_url end
   end') || return 2
  [ "$out" = MISSING_PLATFORM ] && return 3
  printf '%s\n' "$out"
 elif [ "$json_tool" = perl ]; then perl_json assets "$1" "$2"
 else fail 'python3, jq or Perl JSON::PP is required to parse GitHub release JSON'; fi
}
# Print the "version" string of the JSON object on stdin (runtime-manifest.json or goat2-host version output).
json_version() {
 if [ "$json_tool" = python3 ]; then
  python3 -I -c 'import json,sys
try:
 v=json.load(sys.stdin).get("version"); assert isinstance(v,str) and v
except Exception: sys.exit(1)
print(v)'
 elif [ "$json_tool" = jq ]; then
  jq -er 'if (.version|type)=="string" and .version!="" then .version else error("no version") end'
 elif [ "$json_tool" = perl ]; then perl_json version
 else return 1; fi
}
if [ -z "$archive$binary" ]; then
 mkdir "$work/download"
 [ -n "$version" ] || version=latest
 if [ -n "$base" ]; then
  base=${base%/}
  validate_download_url "$base"
  case $base in
   *.json)
    fetch "$base" "$work/host-feed.json" "$base" || fail "could not fetch release feed ($base)"
    parse_code=0; parsed=$(parse_host_feed "$os-$arch" < "$work/host-feed.json") || parse_code=$?
    [ "$parse_code" -ne 3 ] || fail "platform $os-$arch is not published in release feed ($base)"
    [ "$parse_code" -eq 0 ] || fail "invalid release feed JSON ($base)"
    feed_version=$(printf '%s\n' "$parsed" | sed -n '1p')
    asset=$(printf '%s\n' "$parsed" | sed -n '2p')
    asset_url=$(printf '%s\n' "$parsed" | sed -n '3p')
    sums_url=$(printf '%s\n' "$parsed" | sed -n '4p')
    case $feed_version in ''|.|..|*[!A-Za-z0-9._+-]*) fail 'invalid version in release feed';; esac
    validate_asset_name "$asset"
    if [ "$version" = latest ] || [ "$version" = "$feed_version" ]; then
     version=$feed_version
     validate_download_url "$asset_url" "$base"
     validate_download_url "$sums_url" "$base"
     validate_download_url "$sums_url.sig" "$base"
     download_release "$asset" "$asset_url" "$sums_url" "$sums_url.sig" "$base"
    else
     case $version in ''|.|..|*[!A-Za-z0-9._+-]*) fail 'invalid version';; esac
     case $sums_url in
      */"$feed_version"/SHA256SUMS)
       dl_base=${sums_url%/"$feed_version"/SHA256SUMS}/$version
       asset=goat2-host-$os-$arch.tar.gz
       validate_download_url "$dl_base/$asset" "$base"
       validate_download_url "$dl_base/SHA256SUMS" "$base"
       validate_download_url "$dl_base/SHA256SUMS.sig" "$base"
       download_release "$asset" "$dl_base/$asset" "$dl_base/SHA256SUMS" "$dl_base/SHA256SUMS.sig" "$base"
       ;;
      *) fail "release feed ($base) names $feed_version, not $version";;
     esac
    fi
    ;;
   *)
    if [ "$version" = latest ]; then
     validate_download_url "$base/latest" "$base"
     fetch "$base/latest" "$work/latest" "$base" || fail 'could not resolve latest version'
     version=$(tr -d '\r\n' < "$work/latest")
    fi
    case $version in ''|.|..|*[!A-Za-z0-9._+-]*) fail 'invalid version';; esac
    case $base in
     */releases/latest/download) dl_base=${base%/releases/latest/download}/releases/download/$version;;
     *) dl_base=$base/$version;;
    esac
    asset=goat2-host-$os-$arch.tar.gz
    validate_download_url "$dl_base/$asset" "$base"
    validate_download_url "$dl_base/SHA256SUMS" "$base"
    validate_download_url "$dl_base/SHA256SUMS.sig" "$base"
    download_release "$asset" "$dl_base/$asset" "$dl_base/SHA256SUMS" "$dl_base/SHA256SUMS.sig" "$base"
    ;;
  esac
 elif [ "$version" = latest ]; then
  feed_channel=latest; [ "$channel" = nightly ] && feed_channel=nightly
  feed_base=${GOAT2_RELEASE_FEED_BASE_URL:-https://raw.githubusercontent.com/$repo/main/feeds}
  feed_base=${feed_base%/}
  feed_url=$feed_base/host-$feed_channel.json
  validate_download_url "$feed_url"
  if [ "$channel" = stable ]; then
   fetch_stable_feed "$feed_url" "$work/host-feed.json" || fail "could not fetch release feed ($feed_url)"
  else
   fetch "$feed_url" "$work/host-feed.json" "$feed_url" || fail "could not fetch release feed ($feed_url)"
  fi
  parse_code=0; parsed=$(parse_host_feed "$os-$arch" < "$work/host-feed.json") || parse_code=$?
  [ "$parse_code" -ne 3 ] || fail "platform $os-$arch is not published in $channel feed ($feed_url)"
  [ "$parse_code" -eq 0 ] || fail "invalid release feed JSON ($feed_url)"
  version=$(printf '%s\n' "$parsed" | sed -n '1p')
  asset=$(printf '%s\n' "$parsed" | sed -n '2p')
  asset_url=$(printf '%s\n' "$parsed" | sed -n '3p')
  sums_url=$(printf '%s\n' "$parsed" | sed -n '4p')
  case $version in ''|.|..|*[!A-Za-z0-9._+-]*) fail 'invalid version in release feed';; esac
  validate_asset_name "$asset"
  validate_download_url "$asset_url" "$feed_url"
  validate_download_url "$sums_url" "$feed_url"
  validate_download_url "$sums_url.sig" "$feed_url"
  download_release "$asset" "$asset_url" "$sums_url" "$sums_url.sig" "$feed_url"
 else
  case $version in ''|.|..|*[!A-Za-z0-9._+-]*) fail 'invalid version';; esac
  api_base=${GOAT2_GITHUB_API_BASE:-https://api.github.com}
  api_base=${api_base%/}
  rel_url=$api_base/repos/$repo/releases/tags/$version
  validate_download_url "$rel_url"
  fetch_release_metadata "$rel_url"
  parse_code=0; parsed=$(parse_release_assets "$os" "$arch" < "$work/release.json") || parse_code=$?
  [ "$parse_code" -ne 3 ] || fail "platform $os-$arch asset is not published in release $version"
  [ "$parse_code" -eq 0 ] || fail "invalid or ambiguous assets in release $version"
  asset=$(printf '%s\n' "$parsed" | sed -n '1p')
  asset_url=$(printf '%s\n' "$parsed" | sed -n '2p')
  sums_url=$(printf '%s\n' "$parsed" | sed -n '3p')
  sig_url=$(printf '%s\n' "$parsed" | sed -n '4p')
  validate_download_url "$sig_url" "$rel_url"
  validate_asset_name "$asset"
  validate_download_url "$asset_url" "$rel_url"
  validate_download_url "$sums_url" "$rel_url"
  download_release "$asset" "$asset_url" "$sums_url" "$sig_url" "$rel_url"
 fi
fi
[ -z "$version" ] || case $version in .|..|*[!A-Za-z0-9._+-]*) fail 'invalid version';; esac
file=${archive:-$binary}; [ -f "$file" ] || fail "file not found: $file"
sums=$(dirname "$file")/SHA256SUMS
# A caller-supplied digest can pin a local file. download_release already set the signed one for a download.
if [ "$local_file" = 1 ] && [ -z "$sha" ] && [ -f "$sums" ]; then
 verify_sums "$sums"
 signed_checksum "$(basename "$file")"
fi
if [ -z "$sha" ]; then
 if [ -z "$binary" ] || [ "$unverified" != 1 ]; then fail 'SHA256SUMS or --sha256 is required'; fi
 say 'WARNING: installing an unverified binary.'
else
 valid_checksum "$sha"
 [ "$(checksum "$file")" = "$(printf '%s' "$sha" | tr 'A-F' 'a-f')" ] || fail "checksum mismatch for $(basename "$file")"
fi
mkdir "$work/files"
if [ -n "$archive" ]; then
 # Only regular files/directories and relative paths without parent traversal are accepted.
 tar -tzf "$archive" > "$work/list" || fail 'invalid archive'
 while IFS= read -r entry; do case /$entry/ in */../*) fail 'unsafe archive path';; esac; case $entry in /*) fail 'unsafe archive path';; esac; done < "$work/list"
 tar -tvzf "$archive" > "$work/types" || fail 'invalid archive'
 if grep -q '^[^d-]' "$work/types"; then fail 'archive contains links or special files'; fi
 tar -xzf "$archive" --no-same-owner --no-same-permissions -C "$work/files" || fail 'archive extraction failed'
 found=$(find "$work/files" -type f -name goat2-host)
 if [ -z "$found" ] || [ "$(printf '%s\n' "$found" | wc -l | tr -d ' ')" -ne 1 ]; then fail 'archive must contain one goat2-host'; fi
 root=$(dirname "$found")
 if [ "$os" = linux ] || [ "$os" = darwin ]; then
  for piece in $server_pieces; do
   case $piece in
    */) [ -d "$root/$piece" ] && [ ! -L "$root/${piece%/}" ] || fail "archive lacks $piece; it is not a complete GOAT 2 server archive";;
    *) [ -f "$root/$piece" ] && [ ! -L "$root/$piece" ] || fail "archive lacks $piece; it is not a complete GOAT 2 server archive";;
   esac
  done
 fi
 cp "$found" "$work/host"
else cp "$binary" "$work/host"; fi
chmod 755 "$work/host"
if ! host_version=$("$work/host" version 2>"$work/host.err"); then
 host_err=$(cat "$work/host.err" 2>/dev/null || true)
 fail "host binary does not run${host_err:+: $host_err}"
fi
if [ -z "$version" ]; then
 # The release pipeline writes runtime-manifest.json next to the binaries (scripts/release/package-platform-release.ts);
 # the self-updater names a version directory by the version the binary reports (crates/goat2-host/src/update.rs).
 if [ -n "$archive" ]; then
  manifest=$(find "$work/files" -type f -name runtime-manifest.json)
  [ -n "$manifest" ] || fail 'archive has no runtime-manifest.json; pass --version'
  [ "$(printf '%s\n' "$manifest" | wc -l | tr -d ' ')" -eq 1 ] || fail 'archive has more than one runtime-manifest.json; pass --version'
  version=$(json_version < "$manifest") || fail 'cannot read version from runtime-manifest.json (valid JSON and python3, jq or Perl JSON::PP required); pass --version'
  source_name=runtime-manifest.json
 else
  version=$(printf '%s\n' "$host_version" | json_version) || fail 'cannot read the version goat2-host reports (valid JSON and python3, jq or Perl JSON::PP required); pass --version'
  source_name='goat2-host version'
 fi
 case $version in .|..|latest|*[!A-Za-z0-9._+-]*) fail "invalid version in $source_name; pass --version";; esac
 say "Version $version (from $source_name)."
fi
mkdir "$work/version"
if [ -n "$archive" ]; then
 for bin_name in goat2 goat2-acp-mcp-bridge goat2-screen-cell goat2-pen goat2-pen-rust goat2-sandbox-exec; do
  other=$(find "$work/files" -type f -name "$bin_name")
  [ -z "$other" ] || [ "$(printf '%s\n' "$other" | wc -l | tr -d ' ')" -eq 1 ] || fail "multiple $bin_name binaries"
 done
 # The archive folder is the version: helpers, Node, hc and the Pen 2 nodes sit beside goat2-host, where it looks for them
 # (goat2-pen-rust, from releases that ship it, is optional here so an older archive still installs; so is
 # goat2-sandbox-exec, which starts agents behind the Vault fence).
 cp -R "$root/." "$work/version/" || fail 'cannot stage the archive contents'
 for bin_name in goat2-host goat2 goat2-acp-mcp-bridge goat2-screen-cell goat2-pen goat2-pen-rust goat2-sandbox-exec hc cua-driver cua-cursor-theme wayland-helper/install.sh; do
  [ ! -f "$work/version/$bin_name" ] || chmod 755 "$work/version/$bin_name"
 done
 [ -f "$work/version/goat2-sandbox-exec" ] || say 'This archive has no goat2-sandbox-exec: features that need the GOAT sandbox are not available.'
 if [ "$os" = linux ] || [ "$os" = darwin ]; then
  if ! node_err=$("$work/version/node/bin/node" --version 2>&1 >/dev/null); then
   if [ "$os" = linux ]; then
    case $node_err in
     *libatomic.so.1*"cannot open shared object file"*)
      say 'Bundled Node needs libatomic.so.1. Install it (Ubuntu/Debian: sudo apt install libatomic1; Fedora/RHEL: sudo dnf install libatomic), then rerun the installer.';;
    esac
   fi
   fail "the bundled Node (node/bin/node) does not run on this machine${node_err:+: $node_err}"
  fi
 fi
else cp "$work/host" "$work/version/goat2-host"; chmod 755 "$work/version/goat2-host"; fi
[ -f "$work/version/goat2" ] || ln -s goat2-host "$work/version/goat2"
target=$prefix/versions/$version
# The staged folder takes the staging folder's unique name, so a copy nested by the race below is always this install's.
stage_name=$(basename "$work"); mv "$work/version" "$work/$stage_name" || fail 'cannot install version'
published=0
if [ ! -e "$target" ] && [ ! -L "$target" ] && mv "$work/$stage_name" "$target" 2>/dev/null; then
 # A concurrent install that published this version first turns the mv into a move inside it: take the copy back.
 if [ -d "$target/$stage_name" ]; then mv "$target/$stage_name" "$work/version" || fail 'cannot install version'
 else published=1; fi
fi
if [ "$published" = 0 ]; then
 [ -d "$work/version" ] || mv "$work/$stage_name" "$work/version" || fail 'cannot install version'
 [ -e "$target" ] || [ -L "$target" ] || fail 'cannot install version'
 if [ ! -d "$target" ] || [ -L "$target" ]; then fail "version $version already exists with different contents; choose a new version (stop using goat2-host service restart or goat2-host stop if needed)"; fi
 compare=goat2-host' goat2 goat2-acp-mcp-bridge goat2-screen-cell'
 [ -z "$archive" ] || compare=$server_pieces
 # A server archive is compared whole: a changed or missing file anywhere (helper node_modules included) means
 # the installed version is not this archive.
 # A concurrent install's staged copy (named after its .install.* staging folder) may sit inside the published version
 # for a moment before it is moved back out (see the publish above); it is not part of the version.
 if [ -n "$archive" ] && ! diff -r -x '.install.*' "$work/version" "$target" >/dev/null 2>&1; then
  fail "version $version already exists with different contents; choose a new version (stop using goat2-host service restart or goat2-host stop if needed)"
 fi
 for bin_name in $compare; do
  case $bin_name in
   */) [ -d "$target/$bin_name" ] || fail "version $version already exists with different contents; choose a new version (stop using goat2-host service restart or goat2-host stop if needed)"; continue;;
  esac

  if [ -e "$work/version/$bin_name" ] || [ -L "$work/version/$bin_name" ]; then
   if [ ! -f "$target/$bin_name" ] || ! cmp -s "$work/version/$bin_name" "$target/$bin_name"; then fail "version $version already exists with different contents; choose a new version (stop using goat2-host service restart or goat2-host stop if needed)"; fi
  elif [ -e "$target/$bin_name" ] || [ -L "$target/$bin_name" ]; then
   fail "version $version already exists with different contents; choose a new version (stop using goat2-host service restart or goat2-host stop if needed)"
  fi
 done
fi
# Resolve relative prefixes before linking from a different directory.
target=$(CDPATH='' cd "$target" && pwd -P)
bin=$HOME/.local/bin; mkdir -p "$bin"
versions=$(CDPATH='' cd "$prefix/versions" && pwd -P)
# Follow each link, resolving its parent physically. Broken and cyclic links fail closed.
owned_launcher() (
 candidate=$1; hops=0
 while [ -L "$candidate" ]; do
  [ "$hops" -lt 40 ] || exit 1
  parent=$(CDPATH='' cd "$(dirname "$candidate")" 2>/dev/null && pwd -P) || exit 1
  link_target=$(readlink "$candidate") || exit 1
  case $link_target in /*) candidate=$link_target;; *) candidate=$parent/$link_target;; esac
  hops=$((hops + 1))
 done
 [ -f "$candidate" ] || exit 1
 parent=$(CDPATH='' cd "$(dirname "$candidate")" 2>/dev/null && pwd -P) || exit 1
 case $parent/$(basename "$candidate") in "$versions"/*) exit 0;; *) exit 1;; esac
)
# The Linux desktop app links goat2 to <app>/resources/bin/goat2 (apps/desktop/src/cliShim.ts). It gives that one name up
# to a server. A link whose app is gone still names it.
desktop_launcher() (
 [ "${1##*/}" = goat2 ] && [ -L "$1" ] || exit 1
 app=$(readlink "$1") || exit 1
 case $app in */../*) exit 1;; /*/resources/bin/goat2) app=${app%/resources/bin/goat2};; *) exit 1;; esac
 [ -f "$app/goat2-desktop" ] || [ -f "$app/goat2-desktop-nightly" ] || [ ! -e "$1" ]
)
# Validate both slots before changing either, then check again immediately before switching.
check_launcher() {
 path=$1
 if [ -e "$path" ] || [ -L "$path" ]; then
  if [ ! -L "$path" ] || { ! owned_launcher "$path" && ! desktop_launcher "$path"; }; then fail "another launcher is already at $path; it was left unchanged"; fi
 fi
}
for name in goat2-host goat2; do check_launcher "$bin/$name"; done
for name in goat2-host goat2; do
 link=$(mktemp "$bin/.goat2-link.XXXXXXXX") || fail "cannot stage launcher"
 rm -f "$link"
 ln -s "$target/$name" "$link" || fail "cannot stage launcher"
 check_launcher "$bin/$name"
 mv -f "$link" "$bin/$name" || { rm -f "$link"; fail "cannot switch launcher"; }
done
if [ -f "$target/goat2-pen" ]; then
 pen_slot=$bin/goat2-pen
 if [ ! -e "$pen_slot" ] && [ ! -L "$pen_slot" ] || { [ -L "$pen_slot" ] && owned_launcher "$pen_slot"; }; then
  link=$(mktemp "$bin/.goat2-link.XXXXXXXX") || fail "cannot stage goat2-pen launcher"
  rm -f "$link"
  ln -s "$target/goat2-pen" "$link" || fail "cannot stage goat2-pen launcher"
  mv -f "$link" "$pen_slot" || { rm -f "$link"; fail "cannot switch goat2-pen launcher"; }
 fi
fi
host=$bin/goat2-host
say "Installed $version at $target."
case :$PATH: in *:"$bin":*) ;; *) say "Add $bin to PATH.";; esac
# Parse JSON rather than inferring service state from a text match.
json_state() {
 if [ "$json_tool" = python3 ]; then
  python3 -I -c 'import json,sys
try:
 d=json.load(sys.stdin); running=d.get("running"); assert type(running) is bool
 if sys.argv[1] == "service" and running: assert d.get("server", {}).get("owner") == "service"
 print("running" if running else "stopped")
except Exception: sys.exit(1)' "$1"
 elif [ "$json_tool" = jq ]; then
  jq -er --arg kind "$1" 'if (.running | type) != "boolean" then error("invalid status") elif .running and $kind == "service" and .server.owner != "service" then error("invalid owner") elif .running then "running" else "stopped" end'
 elif [ "$json_tool" = perl ]; then perl_json state "$1"
 else return 1; fi
}
service_call() {
 if [ "$preview" = 1 ]; then GOAT2_SERVICE_MUTATE=1 "$host" service "$@"
 else "$host" service "$@"; fi
}
service_install() {
 code=0
 service_call install "$@" >"$work/service-out" 2>&1 || code=$?
 cat "$work/service-out" >&2
 if [ "$code" -eq 0 ]; then return 0; fi
 if [ "$os" != darwin ] && [ "$code" -eq 2 ] && grep -Eq 'not supported on this OS yet|not enabled in this build yet' "$work/service-out"; then
  say 'Service is unavailable in this build or on this OS; the binary is installed.'
  return 2
 fi
 # A loaded macOS service runs a stable copy of its version (stable_install.rs); --no-start never swaps it under the
 # running job. This version is installed; switching the service to it restarts the service, so that is left to the person
 # (or to GOAT's remote update, which installs with --no-service and then runs this command).
 if [ "$os" = darwin ] && [ "$code" -eq 1 ] && grep -q 'loaded service would change; refusing --no-start replacement' "$work/service-out"; then
  say "The running service keeps its current version; $version is installed."
  say "To switch the service to $version (it restarts the service): goat2-host service install --data-dir $(squote "$data")"
  return 3
 fi
 fail "service install failed (exit $code); binary is installed"
}
# Linux without a reachable systemd user manager (containers such as Cursor Cloud VMs, PID 1 tini): the service cannot
# be registered, so a small keepalive loop takes its place: every 30 s it starts the host when goat2-host status says
# none runs. It never starts the Pen 2 node: a 'goat2-pen up' racing a 'goat2-pen leave' would found a new mesh.
user_manager_unavailable() {
 out=$(USER="${USER:-$(id -un 2>/dev/null || printf root)}" service_call status --data-dir "$data" 2>/dev/null) || :
 case $out in *'"user-manager-unavailable"'*) return 0;; esac
 return 1
}
# SSH, cron and other shells without a login session have no XDG_RUNTIME_DIR, so 'systemctl --user' cannot find a
# manager that runs: point at this user's /run/user/<uid> (only a folder this user owns). A user without lingering has
# no manager at all outside a login; on a systemd machine ask logind for lingering (it starts the manager, and the
# service needs it anyway) and look again for up to 10 s before deciding there is none.
user_bus_env() {
 run_dir=/run/user/$(id -u)
 if [ -z "${XDG_RUNTIME_DIR:-}" ] && [ -d "$run_dir" ] && [ -O "$run_dir" ]; then XDG_RUNTIME_DIR=$run_dir; export XDG_RUNTIME_DIR; fi
 if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ] && [ -n "${XDG_RUNTIME_DIR:-}" ] && [ -S "$XDG_RUNTIME_DIR/bus" ]; then
  DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus; export DBUS_SESSION_BUS_ADDRESS
 fi
}
start_user_manager() {
 [ -d /run/systemd/system ] && command -v loginctl >/dev/null 2>&1 || return 1
 loginctl enable-linger --no-ask-password "$(id -un)" >/dev/null 2>&1 || return 1
 deadline=$(($(date +%s) + 10))
 while :; do
  user_bus_env
  user_manager_unavailable || return 0
  [ "$(date +%s)" -lt "$deadline" ] || return 1
  sleep 1
 done
}
no_user_manager() {
 user_bus_env
 user_manager_unavailable || return 1
 ! start_user_manager
}
squote() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"; }
start_keepalive() {
 for tool in setsid flock; do command -v "$tool" >/dev/null 2>&1 || fail "no systemd user manager and no $tool for the keepalive; start the host manually: $host serve --data-dir '$data'"; done
 keep=$prefix/keepalive.sh
 stop_hint="kill \$(cat $(squote "$prefix/keepalive.pid"))"
 # Installs into one prefix take turns from this check until the new keepalive holds keepalive.lock, so two installs
 # for different data folders cannot both pass the check. Fd 8 is closed for every child: none may keep this lock.
 exec 8>"$prefix/keepalive.install.lock" || fail "cannot open $prefix/keepalive.install.lock"
 flock -w 30 8 || fail "another install into $prefix did not finish within 30 seconds; try again"
 reused=0
 if ! flock -n "$prefix/keepalive.lock" true 8>&- 2>/dev/null; then
  # One keepalive per prefix. keepalive.sh describes the running one: it is written only under the install lock and
  # only while no keepalive runs. A running one for another data folder is refused (it would keep its own folder).
  [ -f "$keep" ] || fail "a keepalive already runs for $prefix but $keep is missing; stop it first: $stop_hint"
  grep -Fqx "data=$(squote "$data")" "$keep" || fail "a keepalive for another data folder already runs from $keep; stop it first: $stop_hint"
  reused=1
 else
  rm -f "$prefix/keepalive.pid"
  tmp=$(mktemp "$prefix/.keepalive.XXXXXXXX") || fail 'cannot stage keepalive'
  {
   printf '%s\n' '#!/bin/sh' '# Written by install-goat2-server.sh: keeps goat2-host running where no systemd user manager exists.' 'set -u'
   printf 'prefix=%s\ndata=%s\nhost=%s\ninterval=%s\n' "$(squote "$prefix")" "$(squote "$data")" "$(squote "$host")" "$keepalive_interval"
   cat <<'KEEP'
nap=''
# kill $(cat keepalive.pid) also ends the pending sleep, so the lock is free at once.
trap 'kill "$nap" 2>/dev/null; rm -f "$prefix/keepalive.pid"; exit 0' HUP INT TERM
exec 9>"$prefix/keepalive.lock"
flock -n 9 || exit 0
echo $$ > "$prefix/keepalive.pid"
while :; do
 if ! "$host" status --data-dir "$data" >/dev/null 2>&1 9>&-; then
  echo "$(date -u +%FT%TZ) goat2-host not running; starting it" >> "$prefix/keepalive.log"
  setsid "$host" serve --data-dir "$data" >> "$prefix/host.log" 2>&1 < /dev/null 9>&- &
 fi
 sleep "$interval" 9>&- &
 nap=$!
 wait "$nap"
done
KEEP
  } > "$tmp" || { rm -f "$tmp"; fail 'cannot write keepalive'; }
  if ! chmod 755 "$tmp" || ! mv -f "$tmp" "$keep"; then rm -f "$tmp"; fail 'cannot install keepalive'; fi
  setsid "$keep" < /dev/null > /dev/null 2>&1 8>&- &
  # Hold the install lock until the new keepalive owns keepalive.lock and has written its pid.
  deadline=$(($(date +%s) + 10))
  until [ -s "$prefix/keepalive.pid" ] && ! flock -n "$prefix/keepalive.lock" true 8>&- 2>/dev/null; do
   [ "$(date +%s)" -lt "$deadline" ] || fail "the keepalive did not start within 10 seconds ($keep)"
   sleep 1
  done
 fi
 exec 8>&-
 # A new keepalive checks at once; a running one looks again within its interval. Either way the host then has
 # --start-timeout seconds to answer.
 budget=$start_timeout; why="--start-timeout $start_timeout"
 if [ "$reused" = 1 ]; then
  budget=$((start_timeout + keepalive_interval)); why="the running keepalive's $keepalive_interval s interval plus --start-timeout $start_timeout"
  say "A keepalive already runs for this data folder; it keeps the host it started (to run $version now: goat2-host stop --data-dir $(squote "$data"); the keepalive starts it again)."
 fi
 deadline=$(($(date +%s) + budget))
 until "$host" status --data-dir "$data" >/dev/null 2>&1; do
  [ "$(date +%s)" -lt "$deadline" ] || fail "the keepalive runs but no host answered within $budget seconds ($why); see $prefix/host.log, or pass a larger --start-timeout"
  sleep 1
 done
 # SSH Add a machine reads this line as a running host (goat2-host-service host_prepare KEEPALIVE_RUNNING_CONFIRMATION).
 say 'Keepalive status confirms a running host.'
 say "No systemd user manager here; $keep keeps the host running (stop it: $stop_hint)."
 say "Nothing starts the keepalive again after a reboot or VM rebuild: run setsid $(squote "$keep") </dev/null >/dev/null 2>&1 & (or this installer again); see docs/RELEASE.md."
}
if [ "$service" = 1 ] && [ "$os" = linux ] && no_user_manager; then
 start_keepalive
elif [ "$service" = 1 ]; then
 # Registration alone cannot interrupt a running app or service.
 code=0; service_install --no-start --data-dir "$data" || code=$?
 if [ "$code" -eq 0 ] && { [ "$os" = linux ] || [ "$os" = darwin ]; }; then
  host_code=0; host_status=$("$host" status --data-dir "$data" 2>"$work/status-error") || host_code=$?
  host_state=$(printf '%s\n' "$host_status" | json_state host) || fail 'cannot determine host status (valid JSON and python3, jq or Perl JSON::PP required); service was registered but not started'
  case $host_code:$host_state in 0:running|1:stopped) ;; *) fail 'host status returned an inconsistent result; service was registered but not started';; esac
  if [ "$host_state" = running ]; then
   say 'Service was registered but not started because a host is already running for this data directory.'
   say "To switch later, run: goat2-host stop --data-dir '$data' then goat2-host service restart --data-dir '$data'"
  else
   code=0; service_install --data-dir "$data" || code=$?
   if [ "$code" -eq 0 ]; then
    deadline=$(($(date +%s) + start_timeout)); confirmed=0
    while :; do
     status_code=0; status=$(service_call status --data-dir "$data" 2>/dev/null) || status_code=$?
     if [ "$status_code" -eq 0 ]; then
      state=$(printf '%s\n' "$status" | json_state service) || state=unknown
      if [ "$state" = running ]; then confirmed=1; break; fi
     fi
     [ "$(date +%s)" -lt "$deadline" ] || break
     sleep 1
    done
    [ "$confirmed" = 1 ] || fail "service did not report a running service-owned host within $start_timeout seconds (--start-timeout); check goat2-host service status"
    say 'Service status confirms a running service-owned host.'
   fi
  fi
 elif [ "$code" -eq 0 ]; then
  say 'Service registered without starting; start the host manually.'
 fi
else say 'Service installation skipped.'; fi
say "Manual start: $host serve --data-dir '$data'"
if [ -n "$join" ]; then
 # A positional argument to identity prints its Pen 2 usage and exits before opening state.
 # The Pen 2 node this archive installed beside goat2-host comes first (goat2-host runs that one too), then PATH.
 if [ -f "$target/goat2-pen" ] && [ -x "$target/goat2-pen" ]; then pen=$target/goat2-pen
 else pen=$(command -v goat2-pen 2>/dev/null || :); fi
 verified=0
 if [ -n "$pen" ]; then
  probe_code=0; probe=$("$pen" identity --json goat2-installer-probe 2>&1) || probe_code=$?
  if [ "$probe_code" -eq 2 ] && [ "$probe" = 'usage: goat2-pen identity [--json]' ]; then verified=1; fi
 fi
 # The node goat2-host supervises is <data dir>/pen (crates/goat2-host-peer/src/pen.rs pen_node), so join that one.
 if [ "$verified" = 1 ]; then
  say "Joining with $pen"
  # join starts the node's daemon. An older goat2-pen (one on PATH) writes ~/.ssh/goat2-pen whatever its folder is, so a
  # node outside ~/.goat2 (also not reached through a symlink) gets an ssh folder of its own, as goat2-host gives it.
  retry=
  if [ "$data" != "$HOME/.goat2" ] && [ "$(cd "$data" 2>/dev/null && pwd -P)" != "$(cd "$HOME/.goat2" 2>/dev/null && pwd -P || echo none)" ]; then
   GOAT2_PEN_SSH_DIR=$data/pen/ssh; export GOAT2_PEN_SSH_DIR
   retry="GOAT2_PEN_SSH_DIR=$(squote "$GOAT2_PEN_SSH_DIR") "
  fi
  if ! GOAT2_PEN_HOME=$data/pen "$pen" join "$join"; then
   say 'Generate a fresh Pen invite on the other machine, then replace NEW_INVITE_CODE in this command:'
   say "  ${retry}GOAT2_PEN_HOME=$(squote "$data/pen") $(squote "$pen") join 'NEW_INVITE_CODE'"
   fail 'Pen join failed; host is installed'
  fi
 else say 'Join skipped: verified Pen 2 (goat2-pen) is absent or could not be identified. This machine is not joined.'
  say 'After installing Pen 2, run: goat2-pen join <code>'
 fi
fi
