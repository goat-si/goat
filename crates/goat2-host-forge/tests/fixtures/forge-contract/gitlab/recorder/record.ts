import { execFileSync } from 'node:child_process';
import { createServer as httpServer } from 'node:http';
import { chmod, copyFile, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { isDeepStrictEqual } from 'node:util';
import { registerHooks } from 'node:module';
import { pathToFileURL } from 'node:url';
// The helper test hook redirects outside-workspace bare imports to forge-helper, which
// does not declare this transitive v1 dependency. Resolve its actual workspace exports.
const clientRoot = resolve('packages/goat2-client');
const clientExports = JSON.parse(await readFile(join(clientRoot, 'package.json'), 'utf8')).exports;
registerHooks({resolve(specifier, context, next) {
  if (specifier === '@goat2/client' || specifier.startsWith('@goat2/client/')) {
    const key = specifier === '@goat2/client' ? '.' : `.${specifier.slice('@goat2/client'.length)}`;
    const target = clientExports[key]?.import;
    if (!target) throw Error(`Unknown client export ${specifier}`);
    return next(pathToFileURL(join(clientRoot, target)).href, context);
  }
  return next(specifier, context);
}});
const {makeGitLabAdapter} = await import('../../../../../../../apps/forge-helper/src/drivers/gitlab.ts');
const {createV1Driver, parseV1Settings} = await import('../../../../../../../apps/forge-helper/src/drivers/registry.ts');
const {makeProviderRuntime} = await import('../../../../../../../apps/forge-helper/src/drivers/runtime.ts');
const {createServer} = await import('../../../../../../../apps/forge-helper/src/server.ts');

const root = resolve('crates/goat2-host-forge/tests/fixtures/forge-contract/gitlab');
const origin = 'https://gitlab.example.test', host = 'gitlab.example.test';
const names = process.argv.slice(2).length ? process.argv.slice(2) : (await readdir(join(root, 'scenarios'))).filter(x => x.endsWith('.json')).map(x => x.slice(0, -5)).sort();
for (const name of names) {
  if (!/^[a-z0-9-]+$/.test(name)) throw Error(`invalid scenario name: ${name}`);
  const scenario = JSON.parse(await readFile(join(root, 'scenarios', `${name}.json`), 'utf8'));
  if (scenario.name !== name) throw Error(`${name}: scenario name mismatch`);
  const token = scenario.credential?.value ?? 'synthetic-token-1';
  if (!/^synthetic-[a-zA-Z0-9-]+$/.test(token)) throw Error(`${name}: use a synthetic token`);
  const scratchRoot = join(homedir(), '.cache/goat2/scratch/forge-gitlab-recorder');
  await mkdir(scratchRoot, {recursive: true});
  const dir = await mkdtemp(join(scratchRoot, 'run-'));
  const repo = join(dir, 'repo'), bin = join(dir, 'fake-glab.mjs');
  let runtime; let server; let listener;
  const originalFetch = globalThis.fetch;
  try {
    await mkdir(repo); await copyFile(join(root, 'recorder/fake-glab.mjs'), bin); await chmod(bin, 0o755);
    execFileSync('git', ['init', '--quiet', repo]);
    execFileSync('git', ['-C', repo, 'remote', 'add', 'origin', `${origin}/${scenario.rpc.params.repository}.git`]);
    const remaining = scenario.exchanges.map((x, index) => ({...x, index}));
    const recorded = []; const problems = [];
    const match = (request) => {
      const i = remaining.findIndex(x => x.request.method === request.method && (x.request.path === 'graphql' ? '/api/graphql' : `/api/v4/${x.request.path}`) === request.path && isDeepStrictEqual(x.request.json, request.json));
      if (i < 0) { const message = `${name}: unexpected request ${JSON.stringify(request)}`; problems.push(message); return {mismatch: message}; }
      const [entry] = remaining.splice(i, 1);
      recorded.push({ index: entry.index, request, response: entry.response });
      return entry.response;
    };
    listener = httpServer(async (req, res) => {
      try { let text = ''; for await (const chunk of req) text += chunk; res.end(JSON.stringify(match(JSON.parse(text)))); }
      catch (error) { problems.push(`${name}: fake glab request: ${error}`); res.statusCode = 500; res.end('{}'); }
    });
    await new Promise((ok, fail) => { listener.once('error', fail); listener.listen(0, '127.0.0.1', ok); });
    await writeFile(join(dir, 'config.json'), JSON.stringify({endpoint: `http://127.0.0.1:${listener.address().port}`, token}));
    globalThis.fetch = async (url, init = {}) => {
      const target = new URL(String(url));
      if (target.origin !== origin) throw Error(`${name}: unexpected fetch origin`);
      const request = {method: init.method ?? 'GET', path: target.pathname + target.search, ...(init.body ? {json: JSON.parse(String(init.body))} : {})};
      const response = match(request);
      if (response.mismatch) throw Error(response.mismatch);
      return new Response(response.json === undefined ? (response.body ?? null) : JSON.stringify(response.json), {status: response.status, headers: response.headers});
    };
    runtime = makeProviderRuntime({get: () => ({sourceControlHosts: {}})});
    const settings = parseV1Settings(undefined);
    const frames = new Map(), waiting = new Map();
    server = createServer({makeDriver: () => createV1Driver(settings, {runtime, factories: {gitlab: (shared, signal) => makeGitLabAdapter(shared, {executable: bin, ...(signal ? {signal} : {})})}}), write: (line, done) => {const frame = JSON.parse(line); frames.set(frame.id, frame); waiting.get(frame.id)?.(frame); done();}, diagnostic: () => {}, exit: () => {}});
    const send = async (id, method, params) => { server.handleLine(JSON.stringify({id, method, params})); return frames.get(id) ?? await new Promise(ok => waiting.set(id, ok)); };
    const init = await send(1, 'initialize', {protocol: 1, driver: 'real'}); if (init.error) throw Error(`${name}: initialization failed`);
    let credential = {provider:'gitlab', origin, account:'alice', sourceFingerprint:'configured-alice', value:token};
    if (scenario.credential?.source === 'glab-cli') {
      const identity = await send(2, 'credential.gitlab_cli', {cwd:repo, origin, account:null});
      if (identity.error) throw Error(`${name}: CLI credential failed: ${identity.error.code}`);
      credential = {...identity.result, source:'glab-cli'};
    } else if (scenario.credential) credential = {...credential, ...scenario.credential};
    const frame = await send(3, scenario.rpc.method, {...scenario.rpc.params, cwd:repo, credential});
    // `optional: true` marks an exchange the helper may or may not reach (concurrent reads it
    // abandons after another one failed); every other exchange must be used.
    const unused = remaining.filter(x => x.optional !== true);
    if (unused.length) problems.push(`${name}: unused exchange(s): ${unused.map(x => `${x.request.method} ${x.request.path}`).join(', ')}`);
    if (problems.length) throw Error(problems.join('\n'));
    if (!frame.error && !Object.hasOwn(frame, 'result')) throw Error(`${name}: missing result`);
    const sanitize = value => JSON.parse(JSON.stringify(value, (key, item) => key === 'syncedAt' ? '{{syncedAt}}' : typeof item === 'string' ? item.replaceAll(origin, '{{origin}}').replaceAll(host, '{{host}}').replaceAll(token, '{{token}}') : item));
    // Concurrent glab children reach the matcher in varying order: keep the scenario's order so a
    // recording is reproducible. The Rust replay matches requests regardless of order.
    // Written from the scenario (a match is exact), so a recording does not depend on which
    // optional exchanges this run happened to reach.
    const used = new Set(recorded.map(x => x.index));
    const exchanges = scenario.exchanges.flatMap((x, index) => used.has(index) || x.optional === true ? [{
      request: {method: x.request.method, path: x.request.path === 'graphql' ? '/api/graphql' : `/api/v4/${x.request.path}`, ...(x.request.json === undefined ? {} : {json: x.request.json})},
      response: x.response, ...(x.optional === true ? {optional: true} : {}),
    }] : []);
    const fixture = sanitize({name, provider:'gitlab', rpc:{method:scenario.rpc.method, params:scenario.rpc.params, ...(frame.error ? {error:frame.error.code} : {result:frame.result})}, exchanges});
    await writeFile(join(root, `${name}.json`), JSON.stringify(fixture, null, 2) + '\n');
    console.log(`${name}: recorded ${recorded.length} exchange(s)`);
  } finally {
    globalThis.fetch = originalFetch;
    if (server) await server.close(); else if (runtime) await runtime.dispose();
    if (listener) await new Promise(ok => listener.close(ok));
    await rm(dir, {recursive:true, force:true});
  }
}
