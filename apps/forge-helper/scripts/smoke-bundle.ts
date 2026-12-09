// Run the built helper in a fixed scratch directory containing only its declared dependency closure.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { cpSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const helper = fileURLToPath(new URL("..", import.meta.url));
// The bundle's own runtime range (engines) is proven by running it under a Node from that range,
// not the pinned development Node that executes this script: GOAT2_FORGE_SMOKE_NODE names it.
const runtime = process.env.GOAT2_FORGE_SMOKE_NODE ?? process.execPath;
const scratch = path.join(homedir(), ".cache/goat2/scratch/p3g/helper-smoke");
const modules = path.join(scratch, "node_modules");
rmSync(scratch, { recursive: true, force: true });
mkdirSync(modules, { recursive: true });
cpSync(path.join(helper, "dist"), path.join(scratch, "dist"), { recursive: true, dereference: true });
writeFileSync(path.join(scratch, "package.json"), '{"type":"module","private":true}\n');

type Package = { name: string; version: string; dependencies?: Record<string, string>; optionalDependencies?: Record<string, string>; peerDependencies?: Record<string, string>; peerDependenciesMeta?: Record<string, { optional?: boolean }> };
const declared = JSON.parse(readFileSync(path.join(helper, "package.json"), "utf8")) as { dependencies: Record<string, string> };
assert.deepEqual(Object.keys(declared.dependencies).sort(), ["@effect/platform-node", "diff", "effect", "remark-gfm", "remark-parse", "unified", "yaml"]);
// Package export maps often hide package.json. Follow Node's ancestor lookup without
// importing the package itself, so ESM-only dependencies are staged as well.
function packageManifest(name: string, from: string): string | undefined {
  let dir = path.dirname(from);
  for (;;) {
    const candidate = path.join(dir, "node_modules", ...name.split("/"), "package.json");
    if (existsSync(candidate)) return realpathSync(candidate);
    const parent = path.dirname(dir);
    if (parent === dir) return undefined;
    dir = parent;
  }
}
const queue = Object.keys(declared.dependencies).map((name) => ({ name, from: path.join(helper, "package.json"), optional: false, parentTarget: scratch }));
const copied = new Map<string, string>();
while (queue.length) {
  const next = queue.shift();
  if (next === undefined) break;
  const { name, from, optional, parentTarget } = next;
  const packageJson = packageManifest(name, from);
  if (!packageJson) { if (optional) continue; throw new Error(`Missing dependency: ${name}`); }
  const info = JSON.parse(readFileSync(packageJson, "utf8")) as Package;
  assert.equal(info.name, name);
  const source = path.dirname(packageJson);
  const rootTarget = path.join(modules, ...name.split("/"));
  const rootVersion = copied.get(rootTarget);
  const target = rootVersion === undefined || rootVersion === packageJson ? rootTarget : path.join(parentTarget, "node_modules", ...name.split("/"));
  const previous = copied.get(target);
  if (previous !== undefined) { assert.equal(previous, packageJson, `Conflicting installed versions of ${name}`); continue; }
  copied.set(target, packageJson);
  mkdirSync(path.dirname(target), { recursive: true });
  cpSync(source, target, { recursive: true, dereference: true, filter: (entry) => path.basename(entry) !== "node_modules" });
  for (const dependency of Object.keys(info.dependencies ?? {})) queue.push({ name: dependency, from: packageJson, optional: false, parentTarget: target });
  for (const dependency of Object.keys(info.optionalDependencies ?? {})) queue.push({ name: dependency, from: packageJson, optional: true, parentTarget: target });
  for (const dependency of Object.keys(info.peerDependencies ?? {})) queue.push({ name: dependency, from: packageJson, optional: info.peerDependenciesMeta?.[dependency]?.optional === true, parentTarget: target });
}
function noLinks(directory: string): void {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const file = path.join(directory, entry.name);
    assert.ok(!lstatSync(file).isSymbolicLink(), `Dependency points outside scratch: ${file}`);
    if (entry.isDirectory()) noLinks(file);
  }
}
noLinks(scratch);
function checkBundle(directory: string): void {
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const file = path.join(directory, entry.name);
    if (entry.isDirectory()) { checkBundle(file); continue; }
    if (!entry.name.endsWith(".js")) continue;
    const bundle = readFileSync(file, "utf8");
    assert.doesNotMatch(bundle, /(?:^|\n)\s*(?:import|export)\s[^\n]*\bfrom\s*["']@goat\//);
    assert.doesNotMatch(bundle, /(?:import|require)\s*\(\s*["']@goat\//);
    assert.doesNotMatch(bundle, /source-control-testing\/|shared\/src\/testing\/|src\/fake\.ts/);
  }
}
checkBundle(path.join(scratch, "dist"));
assert.ok(existsSync(path.join(scratch, "dist/main.js")));

type Frame = { id: number; result?: unknown; error?: { code: string } };
async function session(run: (request: (method: string, params?: unknown) => Promise<Frame>) => Promise<void>): Promise<void> {
  const child = spawn(runtime, [path.join(scratch, "dist/main.js")], {
    windowsHide: true,
    cwd: scratch, env: { HOME: scratch, PATH: "", NODE_PATH: "", LANG: "C" }, stdio: ["pipe", "pipe", "pipe"],
  });
  await once(child, "spawn");
  child.stdin.on("error", () => {});
  let stderr = "";
  child.stderr.on("data", (chunk: Buffer) => { stderr += chunk.toString().slice(0, Math.max(0, 4096 - stderr.length)); });
  const pending = new Map<number, { resolve: (frame: Frame) => void; reject: (error: Error) => void }>();
  let protocolFailure: Error | undefined;
  const lines = createInterface({ input: child.stdout });
  lines.on("line", (line) => {
    try {
      const frame = JSON.parse(line) as Frame;
      const waiter = pending.get(frame.id);
      if (!waiter) throw new Error("Unexpected response id");
      pending.delete(frame.id); waiter.resolve(frame);
    } catch (error) {
      protocolFailure = error as Error;
      for (const waiter of pending.values()) waiter.reject(protocolFailure);
      pending.clear();
    }
  });
  const exited = new Promise<number | null>((resolve) => child.once("exit", (code) => {
    for (const waiter of pending.values()) waiter.reject(new Error(`Helper exited before response: ${stderr}`));
    pending.clear(); resolve(code);
  }));
  let id = 0;
  const request = (method: string, params?: unknown) => new Promise<Frame>((resolve, reject) => {
    if (protocolFailure) { reject(protocolFailure); return; }
    const current = ++id;
    pending.set(current, { resolve, reject });
    child.stdin.write(`${JSON.stringify({ id: current, method, ...(params === undefined ? {} : { params }) })}\n`, (error) => { if (error) reject(error); });
  });
  // The child has emitted spawn before the safety bound is armed; this is not a deadline test.
  let timeout: ReturnType<typeof setTimeout> | undefined;
  const deadline = new Promise<never>((_resolve, reject) => { timeout = setTimeout(() => reject(new Error("Helper smoke timed out")), 30_000); });
  try {
    await Promise.race([run(request), deadline]);
    assert.equal(await Promise.race([exited, deadline]), 0, `Helper failed: ${stderr}`);
    if (protocolFailure) throw protocolFailure;
  } finally {
    if (timeout) clearTimeout(timeout);
    if (child.exitCode === null) child.kill();
    lines.close();
  }
}

await session(async (request) => {
  const refused = await request("initialize", { protocol: 1, driver: "v1", settings: { sourceControlHosts: { github: { tokens: { "github.com": "synthetic-secret" } } } } });
  assert.equal(refused.error?.code, "bad_request");
  assert.ok(!JSON.stringify(refused).includes("synthetic-secret"));
  assert.deepEqual((await request("initialize", { protocol: 1, driver: "v1", settings: {} })).result, { protocol: 1, driver: "v1" });
  const providers = (await request("forge.providers", {})).result as Array<{ kind: string; status: string }>;
  assert.deepEqual(providers.map((item) => item.kind), ["github", "cursor-origin", "gitlab", "gitcafe", "forgejo", "bitbucket", "azure-devops"]);
  assert.ok(providers.every((item) => item.status === "available" || item.status === "missing"));
  assert.equal((await request("pr.get", { cwd: scratch, host: "example.test", repository: "a/b", number: 1 })).error?.code, "unavailable");
  assert.deepEqual((await request("shutdown")).result, {});
});
await session(async (request) => {
  assert.equal((await request("initialize", { protocol: 1, driver: "fake" })).error?.code, "unavailable");
  assert.deepEqual((await request("shutdown")).result, {});
});
const runtimeVersion = execFileSync(runtime, ["--version"], { windowsHide: true, encoding: "utf8" }).trim();
console.log(`bundle smoke: OK on Node ${runtimeVersion}; seven provider statuses, credential refusal, fake refusal, clean shutdown; ${copied.size} runtime packages`);
