#!/bin/sh
# pen installer: downloads the pen binary for this machine from the relay and verifies it.
#   curl -fsSL <relay>/install.sh | sh                        (install only; prints what to run next)
#   curl -fsSL <relay>/install.sh | sh -s -- --join <token>   (then join the mesh the token invites to)
#   curl -fsSL <relay>/install.sh | sh -s -- --login          (then sign in with Google; add --yes for scripts)
#   curl -fsSL <relay>/install.sh | sh -s -- --up             (then start a new mesh on this machine)
# --name N names this machine for --join, --login or --up. The node uses every relay in GOAT2_PEN_RELAYS; one or more
# --relay URL replace that list. pen downloads from GOAT2_PEN_RELAY, which invites name in their install line.
set -eu

GOAT2_PEN_RELAY="${GOAT2_PEN_RELAY:-__PEN_RELAY__}"
GOAT2_PEN_RELAYS="${GOAT2_PEN_RELAYS:-__PEN_RELAYS__}"
VERSION="${GOAT2_PEN_VERSION:-__PEN_VERSION__}"
BIN=goat2-pen-rust
JOIN=""
LOGIN=""
UP=""
NAME=""
NO_SERVICE=""
YES=""
RELAYS=""

while [ $# -gt 0 ]; do
	case "$1" in
	--join) JOIN="$2"; shift 2 ;;
	--login) LOGIN=1; shift ;;
	--name) NAME="$2"; shift 2 ;;
	--no-service) NO_SERVICE="--no-service"; shift ;;
	--relay) RELAYS="$RELAYS $2"; shift 2 ;;
	--up) UP=1; shift ;;
	--yes) YES="--yes"; shift ;;
	*) echo "install.sh: unknown argument $1" >&2; exit 2 ;;
	esac
done
if [ -n "$RELAYS" ]; then
	GOAT2_PEN_RELAYS="$RELAYS"
fi
# The relay lists split on spaces below and where $relay_flags expands; never as file globs.
set -f
relay_flags=""
for r in $GOAT2_PEN_RELAYS; do
	relay_flags="$relay_flags --relay $r"
done

case "$(uname -s)" in
Linux) os=linux ;;
Darwin) os=darwin ;;
*) echo "install.sh: unsupported OS $(uname -s)" >&2; exit 1 ;;
esac
case "$(uname -m)" in
x86_64 | amd64) arch=amd64 ;;
aarch64 | arm64) arch=arm64 ;;
*) echo "install.sh: unsupported CPU $(uname -m)" >&2; exit 1 ;;
esac
if [ "$os-$arch" = darwin-amd64 ]; then
	echo "install.sh: there is no build for Macs with an Intel processor" >&2
	exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
	sha() { sha256sum "$1" | cut -d' ' -f1; }
elif command -v shasum >/dev/null 2>&1; then
	sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
else
	echo "install.sh: need sha256sum or shasum" >&2
	exit 1
fi
sha512=""
if command -v sha512sum >/dev/null 2>&1; then
	sha512=sha512sum
elif command -v shasum >/dev/null 2>&1; then
	sha512="shasum -a 512"
fi

fail() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

# On macOS /usr/bin/python3 is a stub that opens an install dialog until the developer tools are installed; never start
# it then.
python3_runs() {
	python3_path="$(command -v python3 2>/dev/null)" || return 1
	python3_path="$(printf '%s' "$python3_path" | tr -s /)"
	if [ "$python3_path" = /usr/bin/python3 ] && command -v xcode-select >/dev/null 2>&1; then
		developer_dir="$(xcode-select -p </dev/null 2>/dev/null)" && [ -x "$developer_dir/usr/bin/python3" ] || return 1
	fi
	python3 -I -c 'import sys' </dev/null >/dev/null 2>&1
}

# Trust only the pinned release Ed25519 public key (apps/desktop/resources/release-public-key.pem).
# Verify the exact SHA256SUMS bytes before parsing or trusting any checksum.
verify_sums() {
	[ -f "$1.sig" ] || fail 'SHA256SUMS.sig is missing'
	cat <"$1" >"$tmp/manifest" || fail 'cannot read SHA256SUMS'
	cat >"$tmp/key.pem" <<'KEY'
-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAFLzv+wXrvx+EKAmcbKvFchCHrDM3iIkFmxHE0Nhud38=
-----END PUBLIC KEY-----
KEY
	# A 64-byte RFC 8032 signature encodes to exactly 88 base64 characters.
	# Round-trip the encoding because openssl base64 can silently ignore malformed characters.
	LC_ALL=C tr -d ' \t\r\n' <"$1.sig" >"$tmp/encoded"
	[ "$(wc -c <"$tmp/encoded" | tr -d ' ')" -eq 88 ] || fail 'invalid SHA256SUMS.sig'
	if command -v openssl >/dev/null 2>&1 && openssl version 2>/dev/null | grep -Eq '^OpenSSL ([3-9]|[1-9][0-9])\.'; then
		openssl base64 -d -A -in "$tmp/encoded" -out "$tmp/signature" 2>/dev/null || fail 'invalid SHA256SUMS.sig'
		[ "$(wc -c <"$tmp/signature" | tr -d ' ')" -eq 64 ] || fail 'invalid SHA256SUMS.sig'
		openssl base64 -A -in "$tmp/signature" 2>/dev/null | cmp -s - "$tmp/encoded" || fail 'invalid SHA256SUMS.sig'
		openssl pkeyutl -verify -rawin -pubin -inkey "$tmp/key.pem" -sigfile "$tmp/signature" \
			-in "$tmp/manifest" >/dev/null 2>&1 || fail 'SHA256SUMS signature verification failed'
		return 0
	fi
	# LibreSSL (macOS) and OpenSSL 1 cannot check Ed25519. Only exit 0 together with the printed word is a verified
	# signature, and 3 or 4 is a refusal; a Python that gives any other answer did not check it, so Perl has to.
	checked=2
	if python3_runs; then
		checked=0
		python3 -I - "$tmp" >"$tmp/verdict" 2>/dev/null <<'PYTHON' || checked=$?
import base64, pathlib, sys
try:
    from cryptography.exceptions import InvalidSignature
    from cryptography.hazmat.backends import default_backend
    from cryptography.hazmat.primitives.serialization import load_pem_public_key
except BaseException:
    sys.exit(2)
root = pathlib.Path(sys.argv[1])
try:
    encoded = (root / "encoded").read_bytes()
    signature = base64.b64decode(encoded, validate=True)
    if len(signature) != 64 or base64.b64encode(signature) != encoded:
        sys.exit(3)
except Exception:
    sys.exit(3)
try:
    # cryptography before 3.1 requires the backend argument.
    key = load_pem_public_key((root / "key.pem").read_bytes(), default_backend())
    key.verify(signature, (root / "manifest").read_bytes())
except InvalidSignature:
    sys.exit(4)
except BaseException:
    sys.exit(2)
print("verified")
PYTHON
		case "$checked" in
		0) [ "$(cat "$tmp/verdict")" = verified ] || checked=2 ;;
		3 | 4) ;;
		*) checked=2 ;;
		esac
	fi
	if [ "$checked" -eq 2 ] && command -v perl >/dev/null 2>&1; then
		checked=0
		PERL5OPT='' PERL5LIB='' PERL_USE_UNSAFE_INC='' PERL_UNICODE=0 PERLIO='' perl - "$tmp" "$sha512" >"$tmp/verdict" 2>/dev/null <<'PERL' || checked=$?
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
	case "$checked" in
	0) [ "$(cat "$tmp/verdict")" = verified ] || fail 'SHA256SUMS signature verification failed' ;;
	2) fail 'SHA256SUMS verification requires OpenSSL 3+, Python 3 with the cryptography package, or 64-bit Perl 5' ;;
	3) fail 'invalid SHA256SUMS.sig' ;;
	*) fail 'SHA256SUMS signature verification failed' ;;
	esac
}

file="$BIN-$os-$arch.gz"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/$BIN-install.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "$GOAT2_PEN_RELAY/dl/$VERSION/SHA256SUMS" -o "$tmp/SHA256SUMS" || fail 'SHA256SUMS download failed'
curl -fsSL "$GOAT2_PEN_RELAY/dl/$VERSION/SHA256SUMS.sig" -o "$tmp/SHA256SUMS.sig" || fail 'SHA256SUMS.sig download failed'
verify_sums "$tmp/SHA256SUMS"
# The one line ending in " <archive>", compared as text (check-public.ts reads it the same way).
want="$(awk -v s=" $file" 'length($0) > length(s) && substr($0, length($0) - length(s) + 1) == s { n++; w = $0; sub(/ .*/, "", w) } END { if (n == 1) print w }' "$tmp/manifest")"
want="$(printf '%s' "$want" | LC_ALL=C tr 'A-F' 'a-f')"
[ "$(printf '%s' "$want" | wc -c | tr -d ' ')" -eq 64 ] || fail "missing or invalid checksum for $file"
case "$want" in *[!0-9a-f]*) fail "missing or invalid checksum for $file" ;; esac
curl -fsSL "$GOAT2_PEN_RELAY/dl/$VERSION/$file" -o "$tmp/$file" || fail "archive download failed for $file"
got="$(sha "$tmp/$file" | LC_ALL=C tr 'A-F' 'a-f')"
if [ "$want" != "$got" ]; then
	fail "checksum mismatch for $file"
fi

mkdir -p "$HOME/.local/bin"
gunzip -c "$tmp/$file" >"$tmp/$BIN"
chmod 0755 "$tmp/$BIN"
mv "$tmp/$BIN" "$HOME/.local/bin/$BIN"
# The command people type. A link, so a service it installs starts goat2-pen-rust.
ln -s "$BIN" "$tmp/goat2-pen"
mv -f "$tmp/goat2-pen" "$HOME/.local/bin/goat2-pen"
# The steps below may exec pen, which skips the EXIT trap, so the download goes now.
rm -rf "$tmp"
trap - EXIT
echo "installed $HOME/.local/bin/$BIN ($VERSION)"
pen=goat2-pen
case ":$PATH:" in
*":$HOME/.local/bin:"*) ;;
*)
	pen="$HOME/.local/bin/goat2-pen"
	# zsh reads .zshenv (in ZDOTDIR when set) in every shell; bash reads the first of its three login
	# profiles in a login shell and ~/.bashrc in other interactive ones (a desktop terminal); fish reads
	# none of these. Positional parameters keep paths with spaces whole under set -f.
	case "${SHELL:-}" in
	*/zsh) set -- "${ZDOTDIR:-$HOME}/.zshenv" ;;
	*/fish) set -- ;;
	*/bash)
		login="$HOME/.profile"
		for p in "$HOME/.bash_profile" "$HOME/.bash_login"; do
			if [ -f "$p" ]; then
				login="$p"
				break
			fi
		done
		set -- "$login" "$HOME/.bashrc"
		;;
	*) set -- "$HOME/.profile" ;;
	esac
	# The line checks PATH first, so a shell that reads two of these files lists the folder once.
	line='case ":$PATH:" in *":$HOME/.local/bin:"*) ;; *) export PATH="$HOME/.local/bin:$PATH" ;; esac'
	mark="# added by pen install.sh (GOAT2_PEN_NO_MODIFY_PATH=1 skips this)"
	if [ "${GOAT2_PEN_NO_MODIFY_PATH:-}" = 1 ]; then
		echo "add $HOME/.local/bin to your PATH to run goat2-pen directly"
	elif [ $# = 0 ]; then
		echo "add $HOME/.local/bin to your PATH to run goat2-pen directly (fish: fish_add_path $HOME/.local/bin)"
	else
		for profile in "$@"; do
			if grep -qF "$mark" "$profile" 2>/dev/null || printf '\n%s %s\n' "$line" "$mark" >>"$profile" 2>/dev/null; then
				echo "added $HOME/.local/bin to your PATH in $profile (new terminals see it)"
			else
				echo "could not write $profile: add $HOME/.local/bin to your PATH to run goat2-pen directly"
			fi
		done
	fi
	;;
esac
"$HOME/.local/bin/$BIN" relay download "$GOAT2_PEN_RELAY" >/dev/null

if [ -n "$JOIN" ]; then
	if [ -n "$NAME" ]; then
		exec "$HOME/.local/bin/$BIN" join "$JOIN" --name "$NAME" $NO_SERVICE
	fi
	exec "$HOME/.local/bin/$BIN" join "$JOIN" $NO_SERVICE
fi
if [ -n "$LOGIN" ]; then
	set -- login $relay_flags $NO_SERVICE $YES
	if [ -n "$NAME" ]; then
		set -- "$@" --name "$NAME"
	fi
	# pen login asks before it founds or joins; under curl | sh stdin is this script, so ask the terminal.
	if (exec </dev/tty) 2>/dev/null; then
		exec "$HOME/.local/bin/$BIN" "$@" </dev/tty
	fi
	exec "$HOME/.local/bin/$BIN" "$@"
fi
if [ -n "$UP" ]; then
	if [ -n "$NAME" ]; then
		exec "$HOME/.local/bin/$BIN" up $relay_flags --name "$NAME" $NO_SERVICE
	fi
	exec "$HOME/.local/bin/$BIN" up $relay_flags $NO_SERVICE
fi
echo "Next: $pen login$relay_flags (sign in with Google), $pen join <token> (an invite), or $pen up$relay_flags (start a new mesh on this machine)."

