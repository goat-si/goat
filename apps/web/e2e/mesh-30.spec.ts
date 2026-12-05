import { chromium, expect, test } from "@playwright/test";
import { spawn, type ChildProcess } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
// mesh-30 (PRD perf.md #14, lane D's gate; contract docs/parity/mesh-30.md "The spec's JSON" and "Phases and gates").
// Run by scripts/mesh-30.sh against lane D's fake 30-machine host; skipped in any other run.
//
// The page is driven over plain CDP in a Chromium this test starts itself (full headless, remote debugging port; a
// child of the test worker, so the runner's CPU sampler sees its processes). A page Playwright attaches to keeps
// document.visibilityState "visible" whatever happens to its window (measured on mac-studio 2026-11-30: minimized
// window, a tab in front, focus emulation off: still "visible"; the same Chromium over plain CDP reports "hidden"), and
// the gate needs the app's own page to be hidden. The page measures itself: long tasks (PerformanceObserver), banners (a
// counting Notification), first-interaction delay (a key press's input delay) and the app's timing hook
// (src/host/perfHook.ts: cards_reset, cards_caught_up with the card count, each notification re-check).

const HOST = process.env.MESH30_HOST_URL;
const TOKEN = process.env.MESH30_TOKEN;
const CONTROL = process.env.MESH30_CONTROL;
const OUT = process.env.MESH30_OUT;
const CARDS = 10_000;
const HOLD_MS = 3_000;
/** The hidden phase is held longer: the runner samples CPU over it (at least 2 s, a few samples). */
const HIDDEN_MS = 5_000;
const CDP_PORT = Number(process.env.MESH30_CDP_PORT ?? 9333);

test.skip(!HOST || !TOKEN || !CONTROL || !OUT, "mesh-30 runs only from scripts/mesh-30.sh");
// The production build the config made in lane scratch goes when the run ends (AGENTS.md disk rules).
test.afterAll(() => {
  rmSync(process.env.MESH30_WEB_DIST ?? join(homedir(), ".cache/goat2/scratch/goat2_ui/mesh30-dist"), { recursive: true, force: true });
});
test.setTimeout(600_000);

interface PageLog {
  longtasks: { start: number; duration: number }[];
  banners: number[];
  events: { name: string; t: number; cards?: number; ms?: number; commit?: number }[];
  inputs: { t: number; delay: number }[];
  /** First task the page could run after the window showed again (return) or after a focus burst began (focus). */
  tasks: { kind: string; t: number; delay: number }[];
}

const PROBES = String.raw`(() => {
  const log = { longtasks: [], banners: [], events: [], inputs: [], tasks: [] };
  window.__mesh30 = log;
  const epoch = () => performance.timeOrigin + performance.now();
  new PerformanceObserver((list) => {
    for (const e of list.getEntries()) log.longtasks.push({ start: performance.timeOrigin + e.startTime, duration: e.duration });
  }).observe({ type: "longtask", buffered: true });
  globalThis.__goat2Perf = (name, data) => {
    log.events.push(Object.assign({ name, t: epoch() }, data));
    // Cards are on screen once the frame after the commit that rendered them has painted.
    // Tied to that commit by its number (the thread sidebar's own commit, ThreadSidebarList).
    if (name === "cards_committed") requestAnimationFrame(() => setTimeout(() => log.events.push({ name: "cards_rendered", t: epoch(), cards: data && data.cards, commit: data && data.commit }), 0));
  };
  class CountingNotification extends EventTarget {
    static permission = "granted";
    static requestPermission() { return Promise.resolve("granted"); }
    constructor() { super(); this.onclick = null; log.banners.push(Date.now()); }
    close() {}
  }
  window.Notification = CountingNotification;
  // How long the page's main thread stays busy from a moment on: the delay until its next task runs.
  const nextTask = (kind, t0) => {
    const channel = new MessageChannel();
    channel.port1.onmessage = () => log.tasks.push({ kind, t: Date.now(), delay: performance.now() - t0 });
    channel.port2.postMessage(0);
  };
  document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") nextTask("return", performance.now()); });
  // A burst of focus changes from inside the page, timed from its start (the focus phase).
  window.__mesh30Burst = () => {
    const t0 = performance.now();
    for (let i = 0; i < 20; i++) window.dispatchEvent(new FocusEvent(i % 2 === 0 ? "blur" : "focus"));
    nextTask("focus", t0);
  };
  addEventListener("keydown", (e) => { log.inputs.push({ t: Date.now(), delay: Math.max(0, performance.now() - e.timeStamp) }); }, true);
  // The client asks the host for a one-time WebSocket ticket first (src/host/transport.ts) and, when that request cannot
  // reach the host at all, retries it forever. lane D's fake host serves only /ws, with no CORS on that port, so the
  // browser fails the request before it is sent and the app never connected (2026-12-05: 0 connections, boot timed out).
  // Until the fake host answers /auth/ws-ticket, a ticket request that cannot reach it is answered 404, which is how the
  // client sees an older host without tickets: it then connects with ?token=. A host that answers is left alone.
  const realFetch = window.fetch.bind(window);
  window.fetch = async (input, init) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    try {
      return await realFetch(input, init);
    } catch (error) {
      if (error?.name === "AbortError" || !new URL(url, location.href).pathname.endsWith("/auth/ws-ticket")) throw error;
      log.events.push({ name: "ws_ticket_unreachable", t: epoch() });
      return new Response(null, { status: 404 });
    }
  };
})();`;

/** A minimal CDP client over the page target's WebSocket. */
async function cdpSession(wsUrl: string) {
  const ws = new WebSocket(wsUrl);
  let id = 0;
  const waits = new Map<number, (d: { result?: unknown; error?: { message: string } }) => void>();
  ws.onmessage = (m) => {
    const d = JSON.parse(String(m.data)) as { id?: number; result?: unknown; error?: { message: string } };
    if (d.id !== undefined) { waits.get(d.id)?.(d); waits.delete(d.id); }
  };
  await new Promise<void>((resolve, reject) => { ws.onopen = () => resolve(); ws.onerror = () => reject(new Error("CDP socket failed")); });
  // A closed socket fails every call still waiting (a page that is gone never answers).
  ws.onclose = () => {
    for (const [i, settle] of waits) { waits.delete(i); settle({ error: { message: "CDP socket closed" } }); }
  };
  const send = <T = Record<string, unknown>>(method: string, params: Record<string, unknown> = {}) =>
    new Promise<T>((resolve, reject) => {
      // A socket that is no longer open never answers: fail at once (review P1 on 5b604f7).
      if (ws.readyState !== WebSocket.OPEN) { reject(new Error(method + ": CDP socket closed")); return; }
      const i = ++id;
      waits.set(i, (d) => (d.error ? reject(new Error(method + ": " + d.error.message)) : resolve(d.result as T)));
      ws.send(JSON.stringify({ id: i, method, params }));
    });
  return { send, close: () => ws.close() };
}

async function control(path: string, body?: unknown) {
  const r = await fetch(CONTROL!.replace(/\/$/, "") + path, body === undefined ? { method: "POST" } : { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
  if (!r.ok) throw new Error(path + " answered " + r.status);
  return r.json();
}

interface Phase { name: string; at: number; extra: Record<string, unknown> }

test("mesh-30: 30 machines, 10,000 cards, hide/return, focus burst, drop, overflow, epoch", async ({ baseURL }) => {
  await expect.poll(async () => (await fetch(CONTROL!.replace(/\/$/, "") + "/ready")).status, { timeout: 120_000 }).toBe(200);
  const profile = join(homedir(), ".cache/goat2/scratch/goat2_ui/mesh30-chrome");
  rmSync(profile, { recursive: true, force: true });
  mkdirSync(profile, { recursive: true });
  const browser: ChildProcess = spawn(chromium.executablePath(), [
    // No macOS Keychain prompt for the cookie key (lane D: without it Chromium hangs on about:blank in an agent shell
    // with no keychain session; Playwright passes the same flags).
    "--use-mock-keychain", "--password-store=basic",
    "--headless=new", "--remote-debugging-port=" + CDP_PORT, "--user-data-dir=" + profile, "--no-first-run", "--no-default-browser-check",
    "--window-size=1440,900", "about:blank",
  ], { stdio: "ignore" });
  const http = "http://127.0.0.1:" + CDP_PORT;
  // What ran so far, written to MESH30_OUT on success and on failure alike, so a run that breaks part-way still shows its
  // phases (lane D: otherwise the gate only sees "no readable JSON").
  const phases: Phase[] = [];
  let readLog: (() => Promise<PageLog>) | null = null;
  let written = false;
  const writeResult = async (error: unknown) => {
    if (written) return;
    let log: PageLog = { longtasks: [], banners: [], events: [], inputs: [], tasks: [] };
    if (error === null) {
      // A run that passed reports what the page measured; a page log it cannot read fails the run (review P1 on 74022e8).
      if (!readLog) throw new Error("mesh-30: no page log to report");
      log = await readLog();
    } else if (readLog) {
      // A run that broke reports what it can within 5 s: the page may be gone (review P1 on 74022e8).
      try {
        log = (await Promise.race([readLog(), new Promise<never>((_, reject) => setTimeout(() => reject(new Error("page log timeout")), 5_000))])) ?? log;
      } catch { /* the page is gone: phases keep only what the spec recorded */ }
    }
    const end = Date.now();
    const entries = phases.map((p, i) => {
      const until = phases[i + 1]?.at ?? end;
      const inside = (t: number) => t >= p.at && t < until;
      return { name: p.name, at: p.at, longtasks: log.longtasks.filter((l) => inside(l.start)), notificationBanners: log.banners.filter(inside).length, ...p.extra };
    });
    // How often the page answered an unreachable /auth/ws-ticket itself (PROBES): nonzero means this run measured the
    // ?token= connect path, not the ticket path a real host takes. Written beside the phases so a reader of the result
    // sees it (the gate reads only the phases).
    const wsTicketFallbacks = log.events.filter((e) => e.name === "ws_ticket_unreachable").length;
    if (wsTicketFallbacks > 0) console.log(`mesh-30: the host did not answer /auth/ws-ticket ${wsTicketFallbacks} time(s); the page connected with ?token= instead`);
    writeFileSync(OUT!, JSON.stringify(error === null ? { phases: entries, wsTicketFallbacks } : { phases: entries, wsTicketFallbacks, error: (error instanceof Error ? error.message : String(error)).replace(/\u001b\[[0-9;]*m/g, "") }, null, 2));
    written = true;
  };
  try {
    let target: { id: string; webSocketDebuggerUrl: string } | undefined;
    await expect.poll(async () => {
      try {
        const list = (await (await fetch(http + "/json/list")).json()) as { id: string; type: string; webSocketDebuggerUrl: string }[];
        target = list.find((t) => t.type === "page");
      } catch { target = undefined; }
      return target !== undefined;
    }, { timeout: 30_000 }).toBe(true);
    const cdp = await cdpSession(target!.webSocketDebuggerUrl);
    const evaluate = async <T>(expression: string) =>
      ((await cdp.send<{ result: { value: T } }>("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result.value);
    const pageLog = () => evaluate<PageLog>("window.__mesh30");
    readLog = pageLog;
    const visibility = () => evaluate<string>("document.visibilityState");
    const windowState = async (windowState: "minimized" | "normal") => {
      const { windowId } = await cdp.send<{ windowId: number }>("Browser.getWindowForTarget");
      await cdp.send("Browser.setWindowBounds", { windowId, bounds: { windowState } });
    };
    const waitEvent = async (name: string, after: number, ok: (e: PageLog["events"][number]) => boolean = () => true, timeout = 120_000) => {
      let found: PageLog["events"][number] | undefined;
      await expect.poll(async () => {
        found = (await pageLog())?.events.find((e) => e.name === name && e.t >= after && ok(e));
        return found !== undefined;
      }, { timeout, intervals: [100, 250, 500] }).toBe(true);
      return found!;
    };
    // First-interaction delay: a key press's input delay, as the page measured it (how long its main thread held it).
    const firstInteraction = async () => {
      const before = Date.now();
      await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Shift", code: "ShiftLeft", windowsVirtualKeyCode: 16 });
      await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Shift", code: "ShiftLeft", windowsVirtualKeyCode: 16 });
      let delay = -1;
      await expect.poll(async () => {
        delay = (await pageLog()).inputs.find((i) => i.t >= before)?.delay ?? -1;
        return delay >= 0;
      }, { timeout: 10_000 }).toBe(true);
      return delay;
    };

    // The first task the page timed after a moment (taskAfter's kind: return or focus).
    const taskAfter = async (kind: string, after: number) => {
      let delay = -1;
      await expect.poll(async () => {
        delay = (await pageLog()).tasks.find((t) => t.kind === kind && t.t >= after)?.delay ?? -1;
        return delay >= 0;
      }, { timeout: 10_000 }).toBe(true);
      return delay;
    };

    const mark = async (name: string) => {
      const at = Date.now();
      await control("/phase", { name, at });
      const phase = { name, at, extra: {} };
      phases.push(phase);
      return phase;
    };

    await cdp.send("Page.enable");
    await cdp.send("Runtime.enable");
    await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: PROBES });

    // boot: load the app against the mesh host and wait for all 10,000 cards (not gated).
    const boot = await mark("boot");
    await cdp.send("Page.navigate", { url: new URL("/?host=" + encodeURIComponent(HOST!) + "&token=" + encodeURIComponent(TOKEN!), baseURL).toString() });
    await waitEvent("cards_caught_up", boot.at, (e) => e.cards === CARDS);
    // Thread mode: its sidebar is the app's card view, whose commits the gate times (rail "Threads"). The rail button is
    // named by aria-label now (it had a title when this spec was written); the app opens on Bot home, so without this
    // click no thread list renders and cards_committed never comes (2026-12-05).
    await evaluate("document.querySelector('button[aria-label=\"Threads\"], [title=\"Threads\"]')?.click(), true");
    await waitEvent("cards_committed", boot.at, (e) => e.cards === CARDS);
    await new Promise((r) => setTimeout(r, HOLD_MS));

    // hidden: the window is minimized; the app's page reports hidden.
    // MESH30_PROFILE=<file>: a CPU profile of the app's page over the hidden window (diagnostics, never gated).
    const profileOut = process.env.MESH30_PROFILE;
    if (profileOut) { await cdp.send("Profiler.enable"); await cdp.send("Profiler.setSamplingInterval", { interval: 200 }); await cdp.send("Profiler.start"); }
    const hidden = await mark("hidden");
    await windowState("minimized");
    await expect.poll(visibility, { timeout: 10_000 }).toBe("hidden");
    await new Promise((r) => setTimeout(r, HIDDEN_MS));
    hidden.extra["visibilityState"] = await visibility();
    if (profileOut) writeFileSync(profileOut, JSON.stringify((await cdp.send<{ profile: unknown }>("Profiler.stop")).profile));

    // return: the window comes back; the first interaction is timed.
    const back = await mark("return");
    // MESH30_PROFILE_RETURN=<file>: a CPU profile from the window's return through the timed interaction (diagnostics).
    const profileReturn = process.env.MESH30_PROFILE_RETURN;
    if (profileReturn) { await cdp.send("Profiler.enable"); await cdp.send("Profiler.setSamplingInterval", { interval: 100 }); await cdp.send("Profiler.start"); }
    await windowState("normal");
    // The key goes out at once (no round trip to the page first), and the page also times its first task after it shows
    // again, so a freeze right after the return counts either way (review P1 on 1e1fd26).
    back.extra["firstInteractionMs"] = await firstInteraction();
    await expect.poll(visibility, { timeout: 10_000 }).toBe("visible");
    // Beside the contract's key input delay: how long the page's main thread was busy once the window showed (its first
    // task's delay), so return work the key happens to miss is still visible (review P1/P2 on 1e1fd26 / b273770).
    back.extra["firstTaskMs"] = await taskAfter("return", back.at);
    // Diagnostics: the longest store notification (React reads and renders) in the second after the return.
    const returned = (await pageLog()).events.filter((e) => e.name === "notify" && e.t >= back.at && e.t < back.at + 1000);
    back.extra["returnNotifyMaxMs"] = returned.length > 0 ? Math.max(...returned.map((e) => e.ms ?? 0)) : 0;
    if (profileReturn) writeFileSync(profileReturn, JSON.stringify((await cdp.send<{ profile: unknown }>("Profiler.stop")).profile));
    await new Promise((r) => setTimeout(r, HOLD_MS));

    // focus: a burst of focus changes (CDP focus emulation plus window focus/blur events), then a timed interaction.
    const focus = await mark("focus");
    for (let i = 0; i < 20; i++) await cdp.send("Emulation.setFocusEmulationEnabled", { enabled: i % 2 === 0 });
    await cdp.send("Emulation.setFocusEmulationEnabled", { enabled: false });
    // The page's own burst (20 focus/blur events in one go), timed from its start to its next task, then a key right away.
    await cdp.send("Runtime.evaluate", { expression: "window.__mesh30Burst()" });
    focus.extra["firstInteractionMs"] = await firstInteraction();
    focus.extra["firstTaskMs"] = await taskAfter("focus", focus.at);
    await new Promise((r) => setTimeout(r, HOLD_MS));

    // drop: every socket goes away; the client reconnects and resumes from its last caught-up cursor. The notification
    // re-checks after the resume are timed (the longest is reported).
    const drop = await mark("drop");
    await control("/drop");
    const resumed = await waitEvent("cards_caught_up", drop.at);
    await new Promise((r) => setTimeout(r, HOLD_MS));
    const rechecks = (await pageLog()).events.filter((e) => e.name === "notifications.recheck" && e.t >= resumed.t);
    // No re-check measured: the field stays out, so the gate fails rather than read a zero (review P2 on 1e1fd26).
    if (rechecks.length > 0) drop.extra["notificationReevalMs"] = Math.max(...rechecks.map((e) => e.ms ?? 0));

    // overflow: the host catches the subscription up in place (no reconnect); wait for that catch-up to arrive.
    const overflow = await mark("overflow");
    await control("/overflow");
    await waitEvent("cards_caught_up", overflow.at);
    await new Promise((r) => setTimeout(r, HOLD_MS));

    // epoch: a real epoch change; the reconnect gets cards_reset and all 10,000 cards, timed until they are on screen.
    const epoch = await mark("epoch");
    await control("/epoch");
    const reset = await waitEvent("cards_reset", epoch.at);
    const caughtUp = await waitEvent("cards_caught_up", reset.t);
    // On screen: React committed the reset cards (PerfCommitProbe reports the count it rendered), and that frame painted.
    const committed = await waitEvent("cards_committed", caughtUp.t, (e) => e.cards === CARDS);
    const rendered = await waitEvent("cards_rendered", committed.t, (e) => e.commit === committed.commit);
    epoch.extra["resetRenderMs"] = rendered.t - reset.t;
    epoch.extra["cardsAfterReset"] = committed.cards ?? 0;
    // Diagnostics beside the gated number: how long the host's 10,000 frames took to arrive, and the client's own part
    // (from cards_caught_up to the cards on screen).
    epoch.extra["resetDeliveryMs"] = caughtUp.t - reset.t;
    epoch.extra["resetApplyRenderMs"] = rendered.t - caughtUp.t;
    await new Promise((r) => setTimeout(r, HOLD_MS));

    await writeResult(null);
    cdp.close();
    // The spec only measures; lane D's gate judges. A failure here means a phase could not be driven.
    expect(phases.map((e) => e.name)).toEqual(["boot", "hidden", "return", "focus", "drop", "overflow", "epoch"]);
  } catch (error) {
    // The original failure is what the test reports; writing the partial result never replaces it (review P1 on 74022e8).
    try { await writeResult(error); } catch (writeError) { console.error("mesh-30: partial result not written", writeError); }
    throw error;
  } finally {
    // Chromium is gone and its profile removed before the test ends (AGENTS.md disk rules; review P2 on 1e1fd26).
    if (browser.exitCode === null) {
      const exited = new Promise((resolve) => browser.once("exit", resolve));
      browser.kill();
      await Promise.race([exited, new Promise((r) => setTimeout(r, 5_000))]);
      if (browser.exitCode === null && browser.signalCode === null) {
        browser.kill("SIGKILL");
        await exited;
      }
    }
    rmSync(profile, { recursive: true, force: true });
  }
});
