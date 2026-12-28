#!/usr/bin/env bash
# Builds the release-channel Pen 2 node, goat2-pen-rust, that every GOAT 2 server archive and desktop bundle ships beside
# goat2-host. The packagers also write it as goat2-pen (GOAT2_PEN_BINARY in server-archive-layout.ts).
#
#   bash scripts/release/build-pen-rust.sh --target <rust target triple|host> --version <semver> --out <file>
#        [--builder cargo|zigbuild|xwin] [-- <extra cargo arguments>]
#
# Run from the repository root. GOAT2_PEN_VERSION=<version> stamps `goat2-pen-rust version` (option_env! in
# crates/goat2-pen-cli/src/verbs/mod.rs); without it the binary says `pen dev` and every bundle check refuses it. The node
# is built in a cargo invocation of its own, so the host binaries' feature resolution (and bytes) stay as they were.
# --target host builds for this machine without --target (target/release, shared with the host build). zigbuild builds
# Linux against glibc 2.28 (the release floor); xwin cross-builds Windows from Linux (the caller sets its CC and flags).
# The environment the release workflows set (RUSTFLAGS path remapping, CARGO_PROFILE_RELEASE_LTO, CC_<target>) applies.
set -euo pipefail

usage() {
	echo "usage: bash scripts/release/build-pen-rust.sh --target <triple|host> --version <semver> --out <file> [--builder cargo|zigbuild|xwin] [-- <cargo args>]" >&2
	exit 2
}
target='' version='' out='' builder=cargo
extra=()
while [ "$#" -gt 0 ]; do
	case $1 in
	--target | --version | --out | --builder)
		[ "$#" -ge 2 ] || usage
		case $1 in --target) target=$2 ;; --version) version=$2 ;; --out) out=$2 ;; --builder) builder=$2 ;; esac
		shift 2
		;;
	--)
		shift
		extra=("$@")
		break
		;;
	-h | --help) usage ;;
	*) echo "build-pen-rust.sh: unknown option $1" >&2; usage ;;
	esac
done
case $target in
host | aarch64-apple-darwin | x86_64-unknown-linux-gnu | aarch64-unknown-linux-gnu | x86_64-pc-windows-msvc | aarch64-pc-windows-msvc) ;;
*) echo "build-pen-rust.sh: --target must be host or a release target triple (got '$target')" >&2; exit 2 ;;
esac
case $version in '' | *[!A-Za-z0-9._+-]*) echo "build-pen-rust.sh: --version must be a semver (got '$version')" >&2; exit 2 ;; esac
case $builder in cargo | zigbuild | xwin) ;; *) echo "build-pen-rust.sh: --builder must be cargo, zigbuild or xwin (got '$builder')" >&2; exit 2 ;; esac
[ -n "$out" ] || { echo "build-pen-rust.sh: --out is required" >&2; exit 2; }
[ -f crates/goat2-pen-cli/Cargo.toml ] || { echo "build-pen-rust.sh: run from the repository root (crates/goat2-pen-cli not found in $PWD)" >&2; exit 2; }
if [ "$target" = host ] && [ "$builder" != cargo ]; then
	echo "build-pen-rust.sh: --target host builds with cargo only" >&2
	exit 2
fi
case $builder in
zigbuild) case $target in *-linux-gnu) ;; *) echo "build-pen-rust.sh: zigbuild is for the Linux targets" >&2; exit 2 ;; esac ;;
xwin) case $target in *-windows-msvc) ;; *) echo "build-pen-rust.sh: xwin is for the Windows targets" >&2; exit 2 ;; esac ;;
esac

exe=''
case $target in *-windows-msvc) exe=.exe ;; host) case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) exe=.exe ;; esac ;; esac
if [ "$target" = host ]; then
	built=target/release/goat2-pen-rust$exe
	target_args=()
else
	built=target/$target/release/goat2-pen-rust$exe
	target_args=(--target "$target")
	# cargo-zigbuild takes the glibc floor as a suffix and still writes target/<triple>/.
	[ "$builder" != zigbuild ] || target_args=(--target "$target.2.28")
fi
case $builder in
cargo) cmd=(cargo build) ;;
zigbuild) cmd=(cargo zigbuild) ;;
xwin) cmd=(cargo xwin build) ;;
esac
# The same unwind flags as the host binaries of this target (scripts/release/unwind-flags.sh).
. "$(dirname "${BASH_SOURCE[0]}")/unwind-flags.sh"
if [ "$target" = host ]; then add_unwind_flags "$(unwind_host_target)"; else add_unwind_flags "$target"; fi
# ${a[@]+...}: bash 3.2 (macOS) treats an empty array as unset under set -u.
GOAT2_PEN_VERSION="$version" "${cmd[@]}" ${extra[@]+"${extra[@]}"} --release --locked ${target_args[@]+"${target_args[@]}"} \
	-p goat2-pen-cli --bin goat2-pen-rust
[ -f "$built" ] || { echo "build-pen-rust.sh: cargo wrote no $built" >&2; exit 1; }

# Absolute: /x, and on Windows (Git Bash) C:/x or C:\x as a PowerShell caller passes it.
absolute() { case $1 in /* | [A-Za-z]:/* | [A-Za-z]:\\*) printf '%s' "$1" ;; *) printf '%s/%s' "$PWD" "$1" ;; esac; }
abs_out=$(absolute "$out")
abs_built=$(absolute "$built")
mkdir -p "$(dirname "$abs_out")"
if [ "$abs_built" != "$abs_out" ]; then
	rm -f "$abs_out"
	cp "$abs_built" "$abs_out"
fi
chmod 755 "$abs_out"

# The binary that runs here (a host build, or a cross build this machine can run) must say this release's version.
host_target=''
case "$(uname -s)-$(uname -m)" in
Darwin-arm64) host_target=aarch64-apple-darwin ;;
Linux-x86_64) host_target=x86_64-unknown-linux-gnu ;;
Linux-aarch64) host_target=aarch64-unknown-linux-gnu ;;
MINGW*-x86_64 | MSYS*-x86_64 | CYGWIN*-x86_64) host_target=x86_64-pc-windows-msvc ;;
MINGW*-aarch64 | MSYS*-aarch64 | CYGWIN*-aarch64 | MINGW*-arm64 | MSYS*-arm64) host_target=aarch64-pc-windows-msvc ;;
esac
if [ "$target" = host ] || [ "$target" = "$host_target" ]; then
	got=$("$abs_out" version 2>&1 || true)
	if [ "$got" != "pen $version" ]; then
		echo "build-pen-rust.sh: $abs_out version printed '$got', expected 'pen $version'" >&2
		exit 1
	fi
	checked="version checked"
else
	checked="cross build, version checked by the bundle verifiers"
fi
bytes=$(wc -c <"$abs_out" | tr -d ' ')
echo "build-pen-rust.sh: built $abs_out ($target, pen $version, release channel, $bytes bytes, $checked)"
