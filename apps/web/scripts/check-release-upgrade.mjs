// Boot the candidate host on old tagged records, then hydrate old renderer drafts through the current reader.
// Only commits ancestral to this release are eligible to supply a tagged draft writer.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";

const web = fileURLToPath(new URL("../", import.meta.url));
const repo = path.resolve(web, "../..");
const binary = process.argv[2] && path.resolve(process.argv[2]);
assert(binary, "Pass the candidate goat2-host binary");
const floor = "goat2-v0.1.0-nightly.20261204.1";
const excluded = process.argv[3];
const git = (...args) => execFileSync("git", args, { cwd: repo, encoding: "utf8", windowsHide: true }).trimEnd();
const supported = git("tag", "--contains", floor, "--merged", "HEAD", "--sort=-version:refname", "--list", "goat2-v*")
  .split("\n").filter((tag) => tag !== excluded && /^goat2-v\d+\.\d+\.\d+(?:-nightly\.[\d.]+)?$/.test(tag));
assert(supported.includes(floor), "Release history is incomplete: fetch the tags and their ancestors");
const tags = new Set([floor]);
// Stable and Nightly have independent profiles. Sample each train separately when enough releases exist.
for (const channel of [supported.filter((tag) => tag.includes("-nightly.")), supported.filter((tag) => !tag.includes("-nightly."))]) {
  for (const index of [0, 2, 9, channel.length - 1]) if (channel[index]) tags.add(channel[index]);
}
const fixture = "crates/goat2-contracts/tests/frozen_v1";
const modulePath = "/src/v1/seam/goat2/composer/composerDraftStore.ts";

// Capture a committed release's producer rather than guessing its storage key or JSON format.
async function checkDraft(tag, id, profile) {
  const storage = new Map();
  Object.defineProperty(globalThis, "localStorage", { configurable: true, value: {
    getItem: (key) => storage.get(key) ?? null, setItem: (key, value) => storage.set(key, value),
    removeItem: (key) => storage.delete(key),
  } });
  const uiPath = "/src/ui-state/uiState.ts";
  const loaded = new Set();
  const server = await createServer({
    root: web, cacheDir: path.join(profile, "vite-cache"), logLevel: "error", server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true, include: [] },
    plugins: [{ name: "tagged-composer-draft-writer", enforce: "pre", load(id) {
      for (const file of [modulePath, uiPath]) {
        if (id === path.join(web, file) + "?release-writer") {
          loaded.add(file);
          return git("show", tag + ":apps/web" + file);
        }
      }
    } }],
  });
  try {
    const old = await server.ssrLoadModule(modulePath + "?release-writer");
    const oldUi = await server.ssrLoadModule(uiPath + "?release-writer");
    assert.deepEqual(loaded, new Set([modulePath, uiPath]), "Tagged producers were not loaded");
    new oldUi.UiStore({}, "goat2.ui.v1").set({ mode: "threads", threadId: id });
    const prompt = tag + " 한글 draft\n// preserve whitespace  ";
    old.setComposerDraftText(old.composerDraftKeyForThread(id), prompt);
    old.setComposerDraftText(old.composerDraftKeyForThread(null), "unsubmitted " + prompt);
    assert(storage.size, "The historical writer did not persist anything");
    const current = await server.ssrLoadModule(modulePath);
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

async function checkHost(tag, profile, card, log) {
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

for (const tag of tags) {
  const profile = await mkdtemp(path.join(tmpdir(), "goat2-upgrade-"));
  try {
    const card = JSON.parse(git("show", tag + ":" + fixture + "/card.json")).card;
    const log = git("show", tag + ":" + fixture + "/goat.jsonl") + "\n";
    await checkHost(tag, profile, card, log);
    await checkDraft(tag, card.id, profile);
    console.log(tag, "→ candidate: thread id, cursor, messages, working folder and unsent drafts preserved");
  } finally {
    await rm(profile, { force: true, recursive: true });
  }
}
