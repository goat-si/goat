#!/usr/bin/env bash
# Regression test for P1-11: scripts/release/setup-zigbuild.sh must never use a predictable
# /tmp/goat2-zigbuild-tools directory or follow a pre-planted symlink there; it must create a
# mode-0700 private mktemp directory.
set -euo pipefail

repo_root="$(cd "$(dirname "$0")/../.." && pwd)"
script="$repo_root/scripts/release/setup-zigbuild.sh"

bash -n "$script"

scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT

# Pre-plant a decoy symlink at $scratch/tmp/goat2-zigbuild-tools pointing to $scratch/victim.
mkdir -p "$scratch/tmp" "$scratch/victim" "$scratch/fake-bin"
ln -s "$scratch/victim" "$scratch/tmp/goat2-zigbuild-tools"

# Stub curl so the script fails right after creating TOOLS_DIR and attempting its first download,
# recording the destination path and its parent permissions.
cat > "$scratch/fake-bin/curl" <<'EOF'
#!/usr/bin/env bash
out=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    *) shift ;;
  esac
done
printf '%s\n' "$out" > "$TEST_RECORD_FILE"
exit 42
EOF
chmod +x "$scratch/fake-bin/curl"

export TEST_RECORD_FILE="$scratch/recorded-dest"
set +e
PATH="$scratch/fake-bin:$PATH" RUNNER_TEMP="" TMPDIR="$scratch/tmp" bash "$script" >"$scratch/out" 2>&1
rc=$?
set -e

if [ "$rc" -eq 0 ]; then
  echo "setup-zigbuild test: expected stubbed curl failure" >&2
  exit 1
fi

dest="$(cat "$TEST_RECORD_FILE" 2>/dev/null || true)"
if [ -z "$dest" ]; then
  echo "setup-zigbuild test: curl was never invoked; output:" >&2
  cat "$scratch/out" >&2
  exit 1
fi

# Destination must NOT be inside the predictable /tmp/goat2-zigbuild-tools symlink or victim dir.
if [ -n "$(ls -A "$scratch/victim")" ]; then
  echo "setup-zigbuild test: pre-planted symlink victim was written to!" >&2
  exit 1
fi

tools_dir="$(dirname "$(dirname "$dest")")"
case "$tools_dir" in
  "$scratch/tmp/goat2-zigbuild-tools")
    echo "setup-zigbuild test: predictable directory path was used: $tools_dir" >&2
    exit 1
    ;;
  "$scratch/tmp/goat2-zigbuild-tools."*)
    ;;
  *)
    echo "setup-zigbuild test: unexpected TOOLS_DIR: $tools_dir" >&2
    exit 1
    ;;
esac

mode="$(stat -c '%a' "$tools_dir")"
if [ "$mode" != "700" ]; then
  echo "setup-zigbuild test: expected TOOLS_DIR mode 700, got $mode" >&2
  exit 1
fi

echo "setup-zigbuild security tests passed"
