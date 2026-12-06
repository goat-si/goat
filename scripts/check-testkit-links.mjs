// Mirrors crates/goat2-host-testkit/tests/links.rs without compiling Rust in PR hygiene.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export function checkLinks(crates) {
  const missing = [];
  let sawHost = false;
  for (const name of readdirSync(crates)) {
    const dir = join(crates, name);
    let manifest;
    try { manifest = readFileSync(join(dir, 'Cargo.toml'), 'utf8'); }
    catch (error) { if (error.code === 'ENOENT' || error.code === 'ENOTDIR') continue; throw error; }
    if (name === 'goat2-host-testkit' || !manifest.split('\n').some(line => line.trimStart().startsWith('goat2-host-testkit'))) continue;
    const tests = join(dir, 'tests');
    try { if (!statSync(tests).isDirectory()) continue; }
    catch (error) { if (error.code === 'ENOENT') continue; throw error; }
    for (const file of readdirSync(tests).filter(file => file.endsWith('.rs')).sort()) {
      if (name === 'goat2-host') sawHost = true;
      if (!readFileSync(join(tests, file), 'utf8').includes('goat2_host_testkit')) missing.push(`${name}/tests/${file}`);
    }
  }
  if (!sawHost) throw new Error('the check must see goat2-host integration tests');
  return missing.sort();
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const crates = join(dirname(fileURLToPath(import.meta.url)), '..', 'crates');
  const missing = checkLinks(crates);
  if (missing.length) {
    console.error('Integration tests must link goat2-host-testkit; add `use goat2_host_testkit as _;`:\n' + missing.join('\n'));
    process.exitCode = 1;
  } else console.log('All testkit integration tests link the testkit');
}
