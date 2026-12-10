import { createHash } from 'node:crypto';
import { appendFile, lstat, readFile, readdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import * as rt from './release-types.ts';
import { signingResult } from './windows-signing.ts';

export const HANDOFF_SCHEMA = 'goat2-windows-handoff-v1';
export const WINDOWS_WORKFLOW_PATH = '.github/workflows/goat2-windows-release.yml';
export const RELEASE_WORKFLOW_PATH = '.github/workflows/goat2-release.yml';
export const WINDOWS_KEYS = ['win-x64', 'win-arm64'] as const;
const shaRe = /^[0-9a-f]{40}$/;
const runRe = /^[1-9][0-9]{0,19}$/;
const requestRe = /^([1-9][0-9]{0,19})-([1-9][0-9]{0,3})$/;
const stableRe = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/;
const nightlyRe = /^((0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*))-nightly\.([0-9]{8}\.)?(0|[1-9][0-9]*)$/;
const nameRe = /^[A-Za-z0-9][A-Za-z0-9._()+ -]*$/;
type Env = Readonly<Record<string, string | undefined>>;
type Io = {env: Env; write: (text: string) => void};
function need(condition: unknown, message: string): asserts condition { if (!condition) throw new Error(message); }
function val(e: Env, key: string): string { return e[key] ?? ''; }
function bindings(e: Env, prefix = '') {
  const get = (k: string) => val(e, prefix + k);
  const sha = get('SHA'), tag = get('TAG'), version = get('VERSION'), channel = get('CHANNEL'), dry = get('DRY_RUN');
  const parentRunId = get('PARENT_RUN_ID'), requestId = get('REQUEST_ID');
  need(shaRe.test(sha), 'invalid sha');
  need(channel === 'stable' ? stableRe.test(version) : channel === 'nightly' && nightlyRe.test(version), 'invalid channel or version');
  need(dry === 'true' || dry === 'false', 'invalid dry run');
  need(tag === `${dry === 'true' ? 'goat2-dryrun-v' : 'goat2-v'}${version}`, 'invalid tag');
  const match = requestRe.exec(requestId);
  need(runRe.test(parentRunId) && match?.[1] === parentRunId, 'invalid parent or request id');
  return {sha, tag, version, channel, dryRun: dry === 'true', parentRunId, requestId, parentRunAttempt: match[2]};
}
function checkKey(key: string) { need(WINDOWS_KEYS.includes(key as typeof WINDOWS_KEYS[number]), 'invalid key'); }
function runId(id: string) { need(runRe.test(id), 'invalid run id'); }
function object(x: unknown): Record<string, any> { need(typeof x === 'object' && x !== null && !Array.isArray(x), 'invalid JSON object'); return x as Record<string, any>; }
export function findChildRun(data: unknown, input: {requestId: string; sha: string}) {
  need(requestRe.test(input.requestId) && shaRe.test(input.sha), 'invalid search binding');
  const runs = object(data).workflow_runs;
  need(Array.isArray(runs), 'invalid runs');
  const found = runs.filter((r: any) => typeof r.display_title === 'string' && r.display_title.endsWith(` [${input.requestId}]`) && r.head_sha === input.sha);
  need(found.length === 1, 'expected exactly one child run');
  const id = String(found[0].id); runId(id); return found[0];
}
async function entries(dir: string) {
  const names = (await readdir(dir)).sort(); need(names.length, 'empty directory');
  return Promise.all(names.map(async name => {
    need(nameRe.test(name), 'invalid filename'); const path = join(dir, name); const info = await lstat(path);
    need(info.isFile() && !info.isSymbolicLink(), 'not a regular file');
    const bytes = await readFile(path); return {name, sha256: createHash('sha256').update(bytes).digest('hex'), size: bytes.length};
  }));
}
async function json(path: string, limited = false) { const info = await lstat(path); need(info.isFile() && !info.isSymbolicLink() && (!limited || info.size <= 1048576), 'invalid JSON file'); return JSON.parse(await readFile(path, 'utf8')); }
function validSigning(s: any) {
  object(s); need(['binaries','desktopExe','installer'].every(k => typeof s[k] === 'boolean'), 'invalid signing parts');
  need(s.total === 3 && s.signedCount === [s.binaries,s.desktopExe,s.installer].filter(Boolean).length, 'invalid signing count');
  need(['mode','policy','trust'].every(k => typeof s[k] === 'string' && /^[a-z0-9-]*$/.test(s[k])), 'invalid signing metadata');
}
function validateManifest(m: any) { object(m); need(m.schema === HANDOFF_SCHEMA, 'invalid schema'); checkKey(m.key); validSigning(m.signing); }
interface HandoffFile {
  name: string;
  sha256: string;
  size: number;
}

function compareFiles(label: string, actual: HandoffFile[], value: unknown): void {
  need(Array.isArray(value), `invalid ${label}`);
  const expected = new Map<string, HandoffFile>();
  for (const entry of value) {
    need(typeof entry === "object" && entry !== null && !Array.isArray(entry), `invalid ${label} entry`);
    const file = entry as Record<string, unknown>;
    need(typeof file.name === "string" && nameRe.test(file.name), `invalid ${label} name`);
    need(typeof file.sha256 === "string" && /^[0-9a-f]{64}$/.test(file.sha256), `invalid ${label} sha256`);
    need(typeof file.size === "number" && Number.isSafeInteger(file.size) && file.size >= 0, `invalid ${label} size`);
    need(!expected.has(file.name), `duplicate ${label} name`);
    expected.set(file.name, { name: file.name, sha256: file.sha256, size: file.size });
  }
  const found = new Map(actual.map((file) => [file.name, file]));
  for (const [name, file] of expected) {
    const observed = found.get(name);
    need(observed, `missing ${label} file: ${name}`);
    need(observed.sha256 === file.sha256, `mismatched ${label} sha256: ${name}`);
    need(observed.size === file.size, `mismatched ${label} size: ${name}`);
  }
  for (const name of found.keys()) {
    need(expected.has(name), `extra ${label} file: ${name}`);
  }
}
function options(args: readonly string[]) { const result: Record<string,string[]> = {}; for (let i=0;i<args.length;i+=2) { const k=args[i], v=args[i+1]; need(k?.startsWith('--') && v && !v.startsWith('--'), 'invalid arguments'); (result[k] ??= []).push(v); } return result; }
function one(args: Record<string,string[]>, key: string) { need(args[key]?.length === 1, `expected ${key}`); return args[key][0]; }
async function output(io: Io, text: string) { need(/^(?:[a-z_]+=[A-Za-z0-9.\/-]+\n)+$/.test(text), 'invalid output'); if (io.env.GITHUB_OUTPUT) await appendFile(io.env.GITHUB_OUTPUT, text); }
async function summary(io: Io, text: string) { if (io.env.GITHUB_STEP_SUMMARY) await appendFile(io.env.GITHUB_STEP_SUMMARY, text + '\n'); }
export async function runCli(argv: readonly string[], io: Io): Promise<number> {
 try {
  const [cmd,...rest]=argv; const a=options(rest), e=io.env;
  if (cmd === 'dispatch-ref') {
    const tag=val(e,'TAG'), sha=val(e,'SHA'), tip=val(e,'GOAT2_TIP_SHA');
    need(/^goat2-(?:dryrun-)?v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:-nightly\.(?:[0-9]{8}\.)?(?:0|[1-9][0-9]*))?$/.test(tag), 'invalid tag');
    let ref: string;
    if (e.EVENT_NAME === 'push') { need(e.REF_TYPE === 'tag' && e.REF_NAME === tag, 'push must match tag'); ref=tag; }
    else { need(e.EVENT_NAME === 'workflow_dispatch' && shaRe.test(sha) && shaRe.test(tip), 'invalid dispatch'); need(tip === sha, `a SignPath-signed Windows build runs on the release commit itself; goat2 is at ${tip.slice(0,12)}, not ${sha.slice(0,12)}: push the tag goat2-dryrun-v<version> (or goat2-v...) at ${sha.slice(0,12)}, or turn GOAT2_SIGNPATH_ENABLED off`); ref='goat2'; }
    await output(io, `ref=${ref}\n`);
  } else if (cmd === 'check-request') {
    const b=bindings(e,'INPUT_'); need(e.EVENT_NAME === 'workflow_dispatch' && e.GITHUB_SHA === b.sha, 'invalid event or sha'); need(e.GITHUB_REF === `refs/tags/${b.tag}` || e.GITHUB_REF === 'refs/heads/goat2', 'invalid ref');
    await output(io, `sha=${b.sha}\nshort_sha=${b.sha.slice(0,12)}\nversion=${b.version}\nchannel=${b.channel}\ntag=${b.tag}\ndry_run=${b.dryRun}\nparent_run_id=${b.parentRunId}\nrequest_id=${b.requestId}\nparent_run_attempt=${b.parentRunAttempt}\n`);
  } else if (cmd === 'check-parent' || cmd === 'check-child') {
    const r=object(await json(one(a,'--run-json'))); const sha=val(e,'SHA'); need(shaRe.test(sha), 'invalid sha');
    if (cmd === 'check-parent') { const id=val(e,'PARENT_RUN_ID'), attempt=val(e,'PARENT_RUN_ATTEMPT'); runId(id); need(/^[1-9][0-9]{0,3}$/.test(attempt), 'invalid attempt'); need(String(r.id)===id && r.path===RELEASE_WORKFLOW_PATH && r.repository?.full_name===e.GITHUB_REPOSITORY && r.head_sha===sha && typeof r.status==='string' && r.status!=='completed' && String(r.run_attempt)===attempt, 'parent mismatch'); }
    else { const id=val(e,'WINDOWS_RUN_ID'), request=val(e,'REQUEST_ID'), ref=val(e,'DISPATCH_REF'); runId(id); need(requestRe.test(request) && (ref === 'goat2' || /^goat2-(?:dryrun-)?v[0-9A-Za-z.\-]+$/.test(ref)), 'invalid child binding'); need(String(r.id)===id && r.path===WINDOWS_WORKFLOW_PATH && r.event==='workflow_dispatch' && r.repository?.full_name===e.GITHUB_REPOSITORY && r.head_repository?.full_name===e.GITHUB_REPOSITORY && r.head_sha===sha && r.head_branch===ref && typeof r.display_title==='string' && r.display_title.endsWith(` [${request}]`) && r.status==='completed' && r.conclusion==='success', 'child mismatch'); }
  } else if (cmd === 'find-child') {
    const r=findChildRun(await json(one(a,'--runs-json')), {requestId:val(e,'REQUEST_ID'),sha:val(e,'SHA')}); await output(io,`run_id=${r.id}\n`);
  } else if (cmd === 'write') {
    const b=bindings(e), key=val(e,'MATRIX_KEY'), windowsRunId=val(e,'GITHUB_RUN_ID'), windowsRunAttempt=val(e,'GITHUB_RUN_ATTEMPT'); checkKey(key); runId(windowsRunId); need(/^[1-9][0-9]{0,3}$/.test(windowsRunAttempt),'invalid attempt');
    const result=signingResult(e); const signing={mode:val(e,'SIGNPATH_MODE'),policy:val(e,'SIGNPATH_POLICY'),trust:val(e,'SIGNPATH_TRUST'),binaries:result.binaries,desktopExe:result.desktopExe,installer:result.installer,signedCount:result.signedCount,total:3}; validSigning(signing);
    const {parentRunAttempt: _attempt,...binding}=b; const manifest={schema:HANDOFF_SCHEMA,key,...binding,windowsRunId,windowsRunAttempt,signing,files:await entries(one(a,'--assets-dir')),reports:await entries(one(a,'--reports-dir'))}; await writeFile(one(a,'--out'),JSON.stringify(manifest,null,2)+'\n');
  } else if (cmd === 'verify') {
    const m=await json(one(a,'--handoff'),true); validateManifest(m); const b=bindings(e), key=one(a,'--key'); checkKey(key); const id=val(e,'WINDOWS_RUN_ID'); runId(id);
    for (const [k,v] of Object.entries({key,sha:b.sha,tag:b.tag,version:b.version,channel:b.channel,dryRun:b.dryRun,parentRunId:b.parentRunId,requestId:b.requestId,windowsRunId:id})) need(m[k]===v, `mismatched ${k}`);
    need(/^[1-9][0-9]{0,3}$/.test(m.windowsRunAttempt),'invalid attempt');
    const files=await entries(one(a,'--assets-dir')), reports=await entries(one(a,'--reports-dir')); compareFiles('files', files, m.files); compareFiles('reports', reports, m.reports);
    const arch=key.slice(4); for (const name of [`GOAT-2-${b.channel}-${b.version}-${b.sha.slice(0,12)}-win-${arch}-setup.exe`,`goat2-host-windows-${arch}.zip`]) need(files.some(f=>f.name===name), 'missing required asset');
  } else if (cmd === 'count') {
    const paths=a['--handoff'] ?? []; need(paths.length===2,'expected two handoffs'); const manifests=await Promise.all(paths.map(p=>json(p,true))); manifests.forEach(validateManifest); need(new Set(manifests.map(m=>m.key)).size===2,'duplicate keys');
    const n=manifests.reduce((sum,m)=>sum+m.signing.signedCount,0), d=6; const enforced=e.GOAT2_SIGNPATH_ENABLED?.trim()==='on' && (e.DRY_RUN!=='false' || e.GOAT2_SIGNPATH_REQUIRED?.trim()==='on'); const blocking=Boolean(enforced && n<d);
    await output(io,`signpath_signed_count=${n}/${d}\nsigned_count=${n}\nsigned_total=${d}\nblocking=${blocking}\n`); const lines=[`signpath_signed_count=${n}/${d}`,...manifests.map(m=>`${m.key}: unsigned: ${['binaries','desktopExe','installer'].filter(k=>!m.signing[k]).join(', ') || 'none'}`)]; await summary(io,lines.join('\n')); if (n<d) io.write(`::${blocking?'error':'warning'}::${lines[0]}\n`);
  } else throw new Error('unknown command');
  return 0;
 } catch (error) { io.write(`::error::${error instanceof Error ? error.message.replace(/[\r\n]/g,' ') : 'handoff failed'}\n`); return 1; }
}
if (rt.isMainModule(import.meta.url)) process.exitCode = await runCli(process.argv.slice(2), {env:process.env,write:s=>process.stdout.write(s)});
