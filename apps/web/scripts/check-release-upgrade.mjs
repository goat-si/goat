// Boot the candidate host on old tagged records, then hydrate old renderer drafts through the current reader.
// Only commits ancestral to this release are eligible to supply a tagged draft writer.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { createServer } from "vite";

const web = fileURLToPath(new URL("../", import.meta.url));
const repo = path.resolve(web, "../..");
const floor = "goat2-v0.1.0-nightly.20261204.1";
const git = (...args) => execFileSync("git", args, { cwd: repo, encoding: "utf8", windowsHide: true }).trimEnd();
const gitQuiet = (...args) =>
  execFileSync("git", args, { cwd: repo, encoding: "utf8", windowsHide: true, stdio: ["pipe", "pipe", "ignore"] }).trimEnd();
const fixture = "crates/goat2-contracts/tests/frozen_v1";
const currentModulePath = "/src/composer/composerDraftStore.ts";
// Historical tags prior to Stage 3 PR-6 (#5247) kept the draft store under the pre-flatten lift path.
const legacySrcPrefix = ["/src", "v1", ""].join("/");
const legacyModulePath = [legacySrcPrefix + "seam", "goat2", "composer", "composerDraftStore.ts"].join("/");

function taggedRepoFileExists(tag, repoRel, cache) {
  if (!repoRel || repoRel.startsWith("..") || path.posix.isAbsolute(repoRel)) return false;
  if (cache?.has(repoRel)) return cache.get(repoRel);
  let exists = false;
  try {
    gitQuiet("cat-file", "-e", tag + ":" + repoRel);
    exists = true;
  } catch {
    exists = false;
  }
  cache?.set(repoRel, exists);
  return exists;
}

function taggedFileExists(tag, rel, cache) {
  return taggedRepoFileExists(tag, "apps/web" + rel, cache);
}

function resolveTaggedRepoFile(tag, repoRel, cache) {
  const normalized = path.posix.normalize(repoRel).replace(/^\/+/, "");
  const candidates = /\.(?:[cm]?[jt]sx?|json)$/.test(normalized)
    ? normalized.endsWith(".js")
      ? [normalized, normalized.slice(0, -3) + ".ts", normalized.slice(0, -3) + ".tsx"]
      : [normalized]
    : [
        normalized + ".ts",
        normalized + ".tsx",
        normalized + "/index.ts",
        normalized + "/index.tsx",
        normalized + ".js",
        normalized + ".mjs",
        normalized + ".cjs",
        normalized + ".json",
      ];
  for (const candidate of candidates) {
    if (taggedRepoFileExists(tag, candidate, cache)) return candidate;
  }
  return null;
}

function resolveTaggedWebFile(tag, rel, cache) {
  const resolved = resolveTaggedRepoFile(tag, "apps/web" + rel, cache);
  return resolved ? resolved.slice("apps/web".length) : null;
}

function loadTaggedWorkspacePackages(tag) {
  const packages = new Map();
  for (const rootDir of ["packages", "packages/v1"]) {
    let dirs;
    try {
      dirs = gitQuiet("ls-tree", "--name-only", tag + ":" + rootDir + "/").split("\n").filter(Boolean);
    } catch {
      continue;
    }
    for (const entry of dirs) {
      const pkgDir = rootDir + "/" + entry;
      const pkgJsonPath = pkgDir + "/package.json";
      try {
        const pkg = JSON.parse(gitQuiet("show", tag + ":" + pkgJsonPath));
        if (typeof pkg?.name === "string" && pkg.name.length > 0 && !packages.has(pkg.name)) {
          packages.set(pkg.name, { dir: pkgDir, pkg });
        }
      } catch {
        // Non-package directory or config file under packages/.
      }
    }
  }
  return packages;
}

function pickExportCondition(target) {
  if (typeof target === "string") return target;
  if (Array.isArray(target)) {
    for (const item of target) {
      const picked = pickExportCondition(item);
      if (picked) return picked;
    }
    return null;
  }
  if (target && typeof target === "object") {
    for (const key of ["import", "default", "node", "browser", "module"]) {
      if (Object.prototype.hasOwnProperty.call(target, key)) {
        const picked = pickExportCondition(target[key]);
        if (picked) return picked;
      }
    }
  }
  return null;
}

function resolvePackageExportTarget(pkg, subpath) {
  const exportsField = pkg.exports;
  if (typeof exportsField === "string") {
    return subpath === "." ? exportsField : null;
  }
  if (exportsField && typeof exportsField === "object") {
    if (Object.prototype.hasOwnProperty.call(exportsField, subpath)) {
      return pickExportCondition(exportsField[subpath]);
    }
    let bestMatch = null;
    for (const [pattern, target] of Object.entries(exportsField)) {
      const star = pattern.indexOf("*");
      if (star === -1 || pattern.indexOf("*", star + 1) !== -1) continue;
      const prefix = pattern.slice(0, star);
      const suffix = pattern.slice(star + 1);
      if (subpath.startsWith(prefix) && subpath.endsWith(suffix) && subpath.length >= prefix.length + suffix.length) {
        if (!bestMatch || prefix.length > bestMatch.prefix.length) {
          const matched = subpath.slice(prefix.length, subpath.length - suffix.length);
          bestMatch = { prefix, target, matched };
        }
      }
    }
    if (bestMatch) {
      const picked = pickExportCondition(bestMatch.target);
      return picked ? picked.replace("*", bestMatch.matched) : null;
    }
    if (subpath === ".") return pickExportCondition(exportsField);
    return null;
  }
  if (subpath === ".") {
    if (typeof pkg.module === "string") return pkg.module;
    if (typeof pkg.main === "string") return pkg.main;
  }
  return null;
}

function resolveTaggedWorkspaceImport(tag, source, taggedPackages, cache) {
  if (!source.startsWith("@goat2/") && !source.startsWith("@goat/")) return null;
  const normalizedSource = source.startsWith("@goat/") ? "@goat2/" + source.slice("@goat/".length) : source;
  const parts = normalizedSource.split("/");
  if (parts.length < 2) return null;
  const pkgName = parts[0] + "/" + parts[1];
  const rawPkgName = source.split("/").slice(0, 2).join("/");
  const entry = taggedPackages.get(rawPkgName) ?? taggedPackages.get(pkgName);
  if (!entry) return null;
  const subpath = parts.length === 2 ? "." : "./" + parts.slice(2).join("/");
  const target = resolvePackageExportTarget(entry.pkg, subpath);
  if (!target) return null;
  const resolved = resolveTaggedRepoFile(tag, path.posix.join(entry.dir, target), cache);
  return resolved ? path.join(repo, resolved) + RELEASE_WRITER_QUERY : null;
}

function taggedModulePath(tag) {
  return taggedFileExists(tag, currentModulePath) ? currentModulePath : legacyModulePath;
}

const RELEASE_WRITER_QUERY = "?release-writer";

// Capture a committed release's producer rather than guessing its storage key or JSON format.
export async function checkDraft(tag, id, profile) {
  const storage = new Map();
  Object.defineProperty(globalThis, "localStorage", { configurable: true, value: {
    getItem: (key) => storage.get(key) ?? null, setItem: (key, value) => storage.set(key, value),
    removeItem: (key) => storage.delete(key),
  } });
  const uiPath = "/src/ui-state/uiState.ts";
  const oldModulePath = taggedModulePath(tag);
  const existsCache = new Map();
  const taggedPackages = loadTaggedWorkspacePackages(tag);
  const loaded = new Set();
  const server = await createServer({
    root: web, cacheDir: path.join(profile, "vite-cache"), logLevel: "error",
    server: { middlewareMode: true, hmr: false, watch: null, fs: { allow: [repo] } },
    optimizeDeps: { noDiscovery: true, include: [] },
    plugins: [{
      name: "tagged-composer-draft-writer",
      enforce: "pre",
      async resolveId(source, importer) {
        if (source.endsWith(RELEASE_WRITER_QUERY)) {
          const rel = source.slice(0, -RELEASE_WRITER_QUERY.length);
          const resolved = resolveTaggedWebFile(tag, rel, existsCache);
          if (resolved) return path.join(web, resolved) + RELEASE_WRITER_QUERY;
        }
        if (importer?.endsWith(RELEASE_WRITER_QUERY)) {
          if (source.startsWith("~/")) {
            const sub = source.slice(2);
            const resolved =
              resolveTaggedWebFile(tag, legacySrcPrefix + sub, existsCache) ??
              resolveTaggedWebFile(tag, "/src/" + sub, existsCache);
            if (resolved) return path.join(web, resolved) + RELEASE_WRITER_QUERY;
          }
          if (source.startsWith("@goat2/") || source.startsWith("@goat/")) {
            const taggedPkgResolved = resolveTaggedWorkspaceImport(tag, source, taggedPackages, existsCache);
            if (taggedPkgResolved) return taggedPkgResolved;
            if (source.startsWith("@goat/")) {
              return this.resolve("@goat2/" + source.slice("@goat/".length), path.join(web, "src/main.tsx"), { skipSelf: true });
            }
          }
          if (source.startsWith(".") || source.startsWith("/src/")) {
            const importerRepoRel = path
              .relative(repo, importer.slice(0, -RELEASE_WRITER_QUERY.length))
              .replace(/\\/g, "/");
            const targetRepoRel = source.startsWith("/src/")
              ? "apps/web" + source
              : path.posix.join(path.posix.dirname(importerRepoRel), source);
            const resolved = resolveTaggedRepoFile(tag, targetRepoRel, existsCache);
            if (resolved) return path.join(repo, resolved) + RELEASE_WRITER_QUERY;
          }
        }
        return null;
      },
      load(moduleId) {
        if (!moduleId.endsWith(RELEASE_WRITER_QUERY)) return null;
        const abs = moduleId.slice(0, -RELEASE_WRITER_QUERY.length);
        const repoRel = path.relative(repo, abs).replace(/\\/g, "/");
        if (!taggedRepoFileExists(tag, repoRel, existsCache)) return null;
        if (repoRel.startsWith("apps/web/")) loaded.add(repoRel.slice("apps/web".length));
        const source = git("show", tag + ":" + repoRel);
        return repoRel.endsWith(".json") ? "export default " + source + ";" : source;
      },
    }],
  });
  try {
    const old = await server.ssrLoadModule(oldModulePath + RELEASE_WRITER_QUERY);
    const oldUi = await server.ssrLoadModule(uiPath + RELEASE_WRITER_QUERY);
    assert(loaded.has(oldModulePath) && loaded.has(uiPath), "Tagged producers were not loaded");
    new oldUi.UiStore({}, "goat2.ui.v1").set({ mode: "threads", threadId: id });
    const prompt = tag + " 한글 draft\n// preserve whitespace  ";
    old.setComposerDraftText(old.composerDraftKeyForThread(id), prompt);
    old.setComposerDraftText(old.composerDraftKeyForThread(null), "unsubmitted " + prompt);
    old.flushComposerDraftPersistence?.();
    assert(storage.size, "The historical writer did not persist anything");
    const current = await server.ssrLoadModule(currentModulePath);
    const newUi = await server.ssrLoadModule(uiPath);
    const navigation = new newUi.UiStore({}, "goat2.ui.v1").get();
    assert.deepEqual([navigation.mode, navigation.threadId], ["threads", id]);
    assert.equal(current.getComposerDraft(current.composerDraftKeyForThread(id)).text, prompt);
    assert.equal(current.getComposerDraft(current.composerDraftKeyForThread(null)).text, "unsubmitted " + prompt);
  } finally {
    await server.close();
    delete globalThis.localStorage;
  }
}

async function readTimeline(socket, threadId) {
  const subId = "upgrade-replay";
  const lines = [];
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(Error("Timed out awaiting the preserved thread")), 20_000);
    socket.onerror = () => { clearTimeout(timer); reject(Error("Candidate host disconnected")); };
    socket.onmessage = ({ data }) => {
      const frame = JSON.parse(data);
      if (frame.subId !== subId) return;
      if (frame.type === "thread_event") lines.push(frame.line);
      if (frame.type === "thread_event_batch") lines.push(...frame.lines);
      if (frame.type === "thread_caught_up") { clearTimeout(timer); resolve({ lines, cursor: frame.cursor }); }
      if (frame.type === "error") { clearTimeout(timer); reject(Error(frame.code)); }
    };
    socket.send(JSON.stringify({ type: "subscribe_thread", subId, threadId }));
  });
}

async function checkHost(binary, tag, profile, card, log) {
  const folder = path.join(profile, "data", "threads", card.id);
  await mkdir(folder, { recursive: true });
  const logPath = path.join(folder, "goat.jsonl");
  await writeFile(logPath, log);
  await writeFile(path.join(folder, "card.json"), git("show", tag + ":" + fixture + "/card.json"));
  const dataDir = path.join(profile, "data");
  const proc = spawn(binary, ["--data-dir", dataDir, "--port", "0"], {
    windowsHide: true, stdio: ["pipe", "ignore", "ignore"],
    env: { ...process.env, HOME: profile, XDG_CONFIG_HOME: path.join(profile, "config"),
      XDG_DATA_HOME: path.join(profile, "share"), GOAT2_ENGINE: "fake", GOAT2_DATA_DIR: dataDir },
  });
  const ended = once(proc, "exit");
  let socket;
  try {
    let record;
    for (let tries = 0; tries < 300; tries++) {
      if (proc.exitCode !== null) throw Error("Candidate host failed to open the historical profile");
      try { record = JSON.parse(await readFile(path.join(dataDir, "host.json"), "utf8")); break; }
      catch { await delay(100); }
    }
    assert(record?.pid === proc.pid, "Candidate host must own this isolated data dir");
    socket = new WebSocket("ws://127.0.0.1:" + record.port + "/ws?token=" + encodeURIComponent(record.token));
    await once(socket, "open", { signal: AbortSignal.timeout(10_000) });
    const { lines, cursor } = await readTimeline(socket, card.id);
    const old = log.trimEnd().split("\n").map((row) => JSON.parse(row));
    assert.equal(cursor.epoch, card.epoch);
    assert(cursor.seq >= card.appliedSeq);
    // Compare real events delivered to the UI, including both sides of the conversation and the engine's cwd.
    for (const event of old.filter((line) => ["thread.created", "input.accepted", "item.completed"].includes(line.type))) {
      const replay = lines.find((entry) => entry.seq === event.seq);
      assert.equal(replay?.type, event.type, "Missing historical event at seq " + event.seq);
      if (event.type === "thread.created") assert.equal(replay.engine.cwd, card.engine.cwd);
      if (event.type === "input.accepted") assert.deepEqual([replay.inputId, replay.text], [event.inputId, event.text]);
      if (event.type === "item.completed") assert.deepEqual([replay.item.id, replay.item.text], [event.item.id, event.item.text]);
    }
    assert((await readFile(logPath, "utf8")).startsWith(log), "Upgrade rewrote historical chat data");
  } finally {
    socket?.close();
    proc.stdin.end();
    if (proc.exitCode === null) proc.kill("SIGTERM");
    const timeout = setTimeout(() => proc.kill("SIGKILL"), 10_000);
    try { await ended; } finally { clearTimeout(timeout); }
  }
}

const isMain = process.argv[1] && pathToFileURL(path.resolve(process.argv[1])).href === import.meta.url;
if (isMain) {
  const binary = process.argv[2] && path.resolve(process.argv[2]);
  assert(binary, "Pass the candidate goat2-host binary");
  const excluded = process.argv[3];
  const supported = git("tag", "--contains", floor, "--merged", "HEAD", "--sort=-version:refname", "--list", "goat2-v*")
    .split("\n").filter((tag) => tag !== excluded && /^goat2-v\d+\.\d+\.\d+(?:-nightly\.[\d.]+)?$/.test(tag));
  assert(supported.includes(floor), "Release history is incomplete: fetch the tags and their ancestors");
  const tags = new Set([floor]);
  // Stable and Nightly have independent profiles. Sample each train separately when enough releases exist.
  for (const channel of [supported.filter((tag) => tag.includes("-nightly.")), supported.filter((tag) => !tag.includes("-nightly."))]) {
    for (const index of [0, 2, 9, channel.length - 1]) if (channel[index]) tags.add(channel[index]);
  }
  for (const tag of tags) {
    const profile = await mkdtemp(path.join(tmpdir(), "goat2-upgrade-"));
    try {
      const card = JSON.parse(git("show", tag + ":" + fixture + "/card.json")).card;
      const log = git("show", tag + ":" + fixture + "/goat.jsonl") + "\n";
      await checkHost(binary, tag, profile, card, log);
      await checkDraft(tag, card.id, profile);
      console.log(tag, "→ candidate: thread id, cursor, messages, working folder and unsent drafts preserved");
    } finally {
      await rm(profile, { force: true, recursive: true });
    }
  }
}
