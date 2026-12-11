#!/usr/bin/env bash
# Stage the platform's pinned native speech engine beside goat2-host.
set -euo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:?usage: stage-speech-engine.sh <out-dir> [goat2-host]}"
HOST="${2:-$REPO/target/release/goat2-host}"
# Ceiling in MiB: the largest pinned engine, linux-x64-cpu-vulkan 0.4.1, is 63.5 MiB; 80 leaves headroom and still
# stops an accidental multi-hundred-MB engine (scripts/stage-speech-engine.test.ts).
MAX_MB="${GOAT2_SPEECH_ENGINE_MAX_MB:-80}"
[[ "$MAX_MB" =~ ^[0-9]+$ ]] || { echo 'invalid GOAT2_SPEECH_ENGINE_MAX_MB' >&2; exit 1; }
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64) tuple=darwin-arm64-metal; lib=libtranscribe.dylib ;;
  Darwin-x86_64) tuple=darwin-x64-cpu; lib=libtranscribe.dylib ;;
  Linux-x86_64) tuple=linux-x64-cpu-vulkan; lib=libtranscribe.so ;;
  Linux-aarch64) tuple=linux-arm64-cpu-vulkan; lib=libtranscribe.so ;;
  MINGW*-x86_64|MSYS*-x86_64) tuple=win32-x64-cpu-vulkan; lib=transcribe.dll ;;
  *) echo 'unsupported speech engine platform' >&2; exit 1 ;;
esac
PKG="$(node - "$REPO/apps/desktop/package.json" "$tuple" <<'NODE'
const { createRequire } = require('node:module');
const { dirname } = require('node:path');
console.log(dirname(createRequire(process.argv[2]).resolve(`@transcribe-cpp/${process.argv[3]}/package.json`)));
NODE
)"
node - "$PKG" "$OUT" "$lib" "$MAX_MB" <<'NODE'
const fs = require('node:fs');
const path = require('node:path');
const [pkg, out, lib, max] = process.argv.slice(2);
const source = fs.realpathSync(pkg);
const dest = path.resolve(out);
if (dest === path.parse(dest).root || dest === source || source.startsWith(dest + path.sep)) throw Error('unsafe output directory');
if (fs.existsSync(dest) && fs.lstatSync(dest).isSymbolicLink()) throw Error('output must not be a symlink');
const inspect = (p) => {
  const stat = fs.lstatSync(p);
  if (stat.isSymbolicLink()) throw Error(`symlink in engine: ${p}`);
  if (stat.isDirectory()) { for (const entry of fs.readdirSync(p)) inspect(path.join(p, entry)); }
  else if (!stat.isFile()) throw Error(`non-regular engine entry: ${p}`);
};
const contract = path.join(source, 'contract.json');
inspect(contract); inspect(path.join(source, 'licenses')); inspect(path.join(source, lib));
const parsed = JSON.parse(fs.readFileSync(contract, 'utf8'));
if (parsed.version !== '0.4.1' || parsed.header_hash !== 'f99ad4169374b8f3') throw Error('speech engine contract mismatch');
const names = fs.readdirSync(source).filter(n => /\.(?:dylib|so(?:\.[0-9.]+)?|dll)$/i.test(n));
if (!names.includes(lib)) throw Error(`missing ${lib}`);
for (const name of names) inspect(path.join(source, name));
fs.rmSync(out, { recursive: true, force: true }); fs.mkdirSync(out, { recursive: true });
for (const name of ['contract.json', 'licenses', ...names]) fs.cpSync(path.join(source, name), path.join(out, name), { recursive: true, dereference: false });
let size = 0;
const measure = p => { const st=fs.lstatSync(p); if (st.isDirectory()) for (const n of fs.readdirSync(p)) measure(path.join(p,n)); else size += st.size; };
inspect(out); measure(out);
if (size > Number(max) * 1024 * 1024) throw Error(`speech engine exceeds ${max} MB`);
console.log(`speech engine staged: ${size} bytes`);
NODE
if [[ -x "$HOST" ]]; then
  PROBE="$(printf '%s\n' '{"id":1,"kind":"probe"}' | env -i PATH=/usr/bin:/bin HOME="$HOME" "$HOST" --speech-worker "$OUT")"
  [[ "$PROBE" == *'"engine":"transcribe-cpp"'* ]] || { echo "speech worker probe failed: $PROBE" >&2; exit 1; }
elif [[ $# -ge 2 ]]; then
  echo "speech worker host is not executable: $HOST" >&2; exit 1
fi
