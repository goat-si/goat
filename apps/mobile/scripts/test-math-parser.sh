#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
parser=node_modules/react-native-enriched-markdown/cpp/enrmrkd
out=../../target/mobile-math-parser
mkdir -p "$out"
trap 'rm -f "$out/probe"' EXIT
cc -I"$parser" "$parser/enrmrkd.c" test-support/math-parser.c -o "$out/probe"
node --input-type=module <<'JS' | "$out/probe" | grep -Fx '가격 $5 ~ $10 $loop $HOME <math>x</math>는 <math>\text{건}</math> <math>y</math> <math>z</math> \(a <code>$code$</code> b\) \[x'
import { nativeMathMarkdown } from "./src/native/nativeMathMarkdown.ts";
process.stdout.write(nativeMathMarkdown("가격 $5 ~ $10 $loop $HOME $x$는 $$\\text{건}$$ \\(y\\) \\[z\\] \\(a `$code$` b\\) \\[x"));
JS
node --input-type=module <<'JS' | "$out/probe" | grep -F '<href>https://api.example.test/users?$select=name</href>https://api.example.test/users?$select=name<code>echo $HOME</code>'
import { nativeMathMarkdown } from "./src/native/nativeMathMarkdown.ts";
process.stdout.write(nativeMathMarkdown("<https://api.example.test/users?$select=name>\n\n- ~~~sh\n  echo $HOME\n  ~~~"));
JS
