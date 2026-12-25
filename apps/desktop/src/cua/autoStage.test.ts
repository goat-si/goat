import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { autoStagedWindows } from "../window/autoStagedWindows.ts";
import { withAutoStage } from "./autoStage.ts";
import type { CuaSafetyBridge } from "./cuaSafetyBridge.ts";
import { parseForegroundLine } from "./stageHostLink.ts";

const HOME = { x: 100, y: 80, width: 1100, height: 780 };
const HOST = { port: 4100, token: "tok" };
const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
});

function rig(options: { platform?: NodeJS.Platform; saved?: string } = {}) {
  const dir = mkdtempSync(join(tmpdir(), "goat-auto-stage-"));
  dirs.push(dir);
  const settingsFile = join(dir, "auto-stage.json");
  if (options.saved !== undefined) writeFileSync(settingsFile, options.saved);
  let bounds = { ...HOME };
  let minimum = [840, 620];
  const win = {
    isDestroyed: () => false,
    isVisible: () => true,
    isMinimized: () => false,
    isFullScreen: () => false,
    isMaximized: () => false,
    getBounds: () => ({ ...bounds }),
    setBounds: (next: Partial<typeof bounds>) => {
      const width = Math.max(minimum[0]!, next.width ?? bounds.width);
      bounds = { ...bounds, ...next, width };
    },
    getMinimumSize: () => [...minimum],
    setMinimumSize: (width: number, height: number) => void (minimum = [width, height]),
  };
  const requests: { url: string; auth: string | undefined; body: unknown }[] = [];
  let lines: ReadableStreamDefaultController<Uint8Array> | null = null;
  const fetch = (async (url: string, init: RequestInit) => {
    const path = new URL(url).pathname.replace("/api/computer-use/stage", "");
    const body = typeof init.body === "string" ? JSON.parse(init.body) : undefined;
    requests.push({ url: path, auth: (init.headers as Record<string, string>)["Authorization"], body });
    if (path === "/foreground") {
      return new Response(new ReadableStream<Uint8Array>({ start: (controller) => void (lines = controller) }));
    }
    return Response.json(path === "/place" ? { status: "placed", frame: body.frame } : { status: "restored" });
  }) as typeof globalThis.fetch;
  const base = { updateHost: () => {}, dispose: () => {} } as unknown as CuaSafetyBridge;
  const timers = new Map<number, () => void>();
  let id = 0;
  const bridge = withAutoStage(base, {
    platform: options.platform ?? "darwin",
    settingsFile,
    mainWindow: () => win,
    workAreaFor: () => ({ x: 0, y: 25, width: 1440, height: 875 }),
    log: () => {},
    fetch,
    setTimer: (run) => {
      timers.set(++id, run);
      return id;
    },
    clearTimer: (handle) => void timers.delete(handle as number),
  });
  const settle = async () => {
    for (let round = 0; round < 6; round += 1) {
      await new Promise((resolve) => setImmediate(resolve));
      for (const [key, run] of [...timers]) {
        timers.delete(key);
        run();
      }
    }
  };
  const say = (foreground: unknown) => lines!.enqueue(new TextEncoder().encode(`${JSON.stringify({ foreground })}\n`));
  return { bridge, win, settingsFile, requests, settle, say };
}

describe("auto stage in the desktop shell", () => {
  it("is off until a person turns it on, and keeps the choice", () => {
    const { bridge, requests, settingsFile } = rig();
    bridge.updateHost(HOST);
    assert.deepEqual(bridge.autoStage.state(), { supported: true, enabled: false });
    assert.equal(requests.length, 0);
    assert.deepEqual(bridge.autoStage.setEnabled(true), { supported: true, enabled: true });
    assert.deepEqual(JSON.parse(readFileSync(settingsFile, "utf8")), { enabled: true });
    assert.equal(requests[0]?.url, "/foreground");
    assert.equal(rig({ saved: "{broken" }).bridge.autoStage.state().enabled, false);
    const windows = rig({ platform: "win32", saved: '{"enabled":true}' }).bridge;
    assert.deepEqual(windows.autoStage.setEnabled(true), { supported: false, enabled: false });
  });

  it("stages the held window with GOAT below its usual minimum width, then brings back both", async () => {
    const { bridge, win, requests, settle, say } = rig({ saved: '{"enabled":true}' });
    bridge.updateHost(HOST);
    await settle();
    say({ pid: 42, windowId: 7 });
    await settle();
    assert.deepEqual(win.getBounds(), { x: 0, y: 25, width: 547, height: 875 });
    assert.deepEqual(autoStagedWindows.get(win), HOME, "the person's own bounds are the ones to save");
    assert.deepEqual(requests.find((request) => request.url === "/place"), {
      url: "/place",
      auth: "Bearer tok",
      body: { pid: 42, windowId: 7, frame: { x: 547, y: 25, w: 893, h: 875 } },
    });
    say(null);
    await settle();
    assert.deepEqual(win.getBounds(), HOME);
    assert.deepEqual(win.getMinimumSize(), [840, 620]);
    assert.equal(autoStagedWindows.has(win), false);
    assert.equal(requests.at(-1)?.url, "/restore");
  });

  it("brings GOAT back when the host goes away", async () => {
    const { bridge, win, settle, say } = rig({ saved: '{"enabled":true}' });
    bridge.updateHost(HOST);
    await settle();
    say({ pid: 42, windowId: 7 });
    await settle();
    bridge.updateHost(null);
    await settle();
    assert.deepEqual(win.getBounds(), HOME);
  });

  it("reads only well-formed foreground lines", () => {
    assert.deepEqual(parseForegroundLine('{"foreground":{"pid":4,"windowId":2}}'), { pid: 4, windowId: 2 });
    assert.equal(parseForegroundLine('{"foreground":null}'), null);
    assert.equal(parseForegroundLine('{"foreground":{"pid":"4","windowId":2}}'), null);
    for (const line of ["", "[]", "{", '{"active":true}']) assert.equal(parseForegroundLine(line), undefined);
  });
});
