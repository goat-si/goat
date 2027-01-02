// discipline-allow: test-no-duplicate-sibling-file The sandboxed frame and layout checks need Chromium, which the jsdom suite cannot provide.
// discipline-allow: test-bloat-ratio What a person typed and what a loaded page may reach exist only in a real sandboxed frame. GoatAppFrame and GoatAppsStore share this one Chromium suite.
import { afterEach, describe, expect, it, vi } from "vitest";
import { createElement, Fragment } from "react";
import { createRoot } from "react-dom/client";
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { OFFICIAL_APPS_CATALOG } from "./catalog.ts";
import { GoatAppPages } from "./GoatAppPages.tsx";
import { GoatAppDockSurface } from "./GoatAppDockSurface.tsx";
import { appPageId } from "./appPages.ts";
import { goatAppsStore, useGoatAppsState } from "./GoatAppsStore.ts";
import { GoatAppUtilityMenu } from "./GoatAppsTabBar.tsx";
import { onOpenGoatAppsHub } from "./navigation.ts";
import { SidebarPin } from "./appPins.tsx";
import { SidebarApps } from "./SidebarApps.tsx";
import "../app.css";
import { page, userEvent } from "vitest/browser";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import { GoatAppsMode } from "./GoatAppsMode.tsx";
import type { InstalledGoatApp } from "./types.ts";
import { attachGoatAppBridge } from "./appBridge.ts";

function buildTestAppBootstrap(): string {
  return [
    "<script>(function(){'use strict';",
    "var ch=new MessageChannel(),port=ch.port1,nextId=1,pending=new Map(),kvSubs=new Set(),toolHandlers=new Map();",
    "function invoke(type,op,args){return new Promise(function(resolve,reject){var id=nextId++;pending.set(id,{resolve:resolve,reject:reject});port.postMessage({type:type,id:id,op:op,args:args||{}});});}",
    "port.onmessage=function(ev){var m=ev.data;if(!m||typeof m!=='object')return;",
    "if(m.type==='goat.storage.event'&&m.event==='kv_changed'){kvSubs.forEach(function(fn){try{fn({key:m.key,rev:m.rev,op:m.op,source:m.source});}catch(_){}});return;}",
    "if(m.type==='goat.tool.call'){var callId=m.callId,name=m.name,handler=toolHandlers.get(name);",
    "if(!handler){port.postMessage({type:'goat.tool.result',callId:callId,ok:false,code:'tool_not_found',message:'No handler registered for tool: '+name});return;}",
    "Promise.resolve().then(function(){return handler(m.args||{});}).then(",
    "function(val){port.postMessage({type:'goat.tool.result',callId:callId,ok:true,value:val});},",
    "function(err){port.postMessage({type:'goat.tool.result',callId:callId,ok:false,code:(err&&err.code)||'tool_error',message:err&&err.message?String(err.message):String(err)});}",
    ");return;}",
    "if(typeof m.id==='number'&&pending.has(m.id)){var slot=pending.get(m.id);pending.delete(m.id);if(m.ok){slot.resolve(m.value);}else{var e=new Error(m.code||'bridge_error');e.code=m.code||'bridge_error';if(typeof m.currentRev==='number')e.currentRev=m.currentRev;slot.reject(e);}}};",
    "window.parent.postMessage({type:'goat.bridge.hello',bridges:['storage','composer','tools']},'*',[ch.port2]);",
    "var goat=window.goat||{};",
    "Object.defineProperty(goat,'storage',{enumerable:true,value:Object.freeze({get:function(k){return invoke('goat.storage','get',{key:String(k)});},getWithRev:function(k){return invoke('goat.storage','getWithRev',{key:String(k)});},set:function(k,v,o){var a={key:String(k),value:String(v)};if(o&&typeof o.expectedRev==='number')a.expectedRev=o.expectedRev;if(o&&typeof o.keepConflict==='boolean')a.keepConflict=o.keepConflict;return invoke('goat.storage','set',a);},delete:function(k,o){var a={key:String(k)};if(o&&typeof o.expectedRev==='number')a.expectedRev=o.expectedRev;return invoke('goat.storage','delete',a);},keys:function(p){var a={};if(typeof p==='string')a.prefix=p;return invoke('goat.storage','keys',a);},onChange:function(cb){if(typeof cb==='function')kvSubs.add(cb);return function(){kvSubs.delete(cb);};}})});",
    "Object.defineProperty(goat,'composer',{enumerable:true,value:Object.freeze({attachChip:function(chip){return invoke('goat.composer','attachChip',{chip:chip});}})});",
    "Object.defineProperty(goat,'tools',{enumerable:true,value:Object.freeze({handle:function(name,fn){if(typeof name==='string'&&typeof fn==='function'){toolHandlers.set(name,fn);}return function(){if(toolHandlers.get(name)===fn)toolHandlers.delete(name);};}})});",
    "window.goat=goat;})();</script>",
  ].join("");
}
import { setAppsHttpTransportForTest, type AppsHttpTransport } from "./appsApi.ts";
import {
  __resetAppComposerChipsForTests,
  formatAppComposerChipsForSend,
  getAppComposerChips,
  setActiveComposerDraftKey,
} from "./composerAppChips.ts";
import { GoatAppToolRelay } from "./toolRelay.ts";
import type { AppToolResultPayload } from "./types.ts";

const frames: HTMLIFrameElement[] = [];

/** Gives a thread the tab of an app, as opening it does, and answers the key of its panel. */
function tabOf(appId: string, threadId: string | null = null): string {
  const ref = rightPanelThreadRef(threadId);
  useRightPanelStore.getState().openGoatApp(ref, { appId, title: "" });
  return scopedThreadKey(ref);
}

afterEach(() => {
  for (const frame of frames.splice(0)) frame.remove();
  setAppsHttpTransportForTest(null);
  __resetAppComposerChipsForTests();
});

function sandboxed(html: string): HTMLIFrameElement {
  const iframe = document.createElement("iframe");
  iframe.setAttribute("sandbox", "allow-scripts");
  iframe.srcdoc = html;
  frames.push(iframe);
  return iframe;
}

function waitForMarker(marker: string): Promise<unknown> {
  return new Promise((resolve) => {
    const onMessage = (ev: MessageEvent) => {
      if (ev.data && ev.data.marker === marker) {
        window.removeEventListener("message", onMessage);
        resolve(ev.data.data);
      }
    };
    window.addEventListener("message", onMessage);
  });
}

describe("GOAT Apps Shell Bridge v2 + /api/artifacts/storage/events long-poll (Chromium sandbox)", () => {
  it("handles storage v2 + HTTP 409 conflict, composer.attachChip, and long-poll kv_changed + app_tool_call -> /api/apps/rpc/tool_result", async () => {
    setActiveComposerDraftKey("thread-canvas-1");

    const kv = new Map<string, { value: string; rev: number }>();
    const setRequests: Array<Record<string, unknown>> = [];
    const delivered = Promise.withResolvers<void>();
    const toolResultsPosted: Array<{ url: string; auth: string | null; body: AppToolResultPayload }> = [];
    const queuedPollEvents: Array<Record<string, unknown>> = [];
    let pollWaiter: (() => void) | null = null;
    let pollSeq = 0;

    const pushHostEvent = (ev: Record<string, unknown>) => {
      queuedPollEvents.push(ev);
      const wake = pollWaiter;
      pollWaiter = null;
      wake?.();
    };

    const fetcher = (async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      const body = (init?.body ? JSON.parse(String(init.body)) : {}) as Record<string, unknown>;
      const auth = new Headers(init?.headers).get("authorization");

      if (auth === "Bearer handle-before-the-host-restarted") return Response.json({ code: "stale_frame" }, { status: 403 });
      if (url.endsWith("/api/apps/rpc/tool_result")) {
        toolResultsPosted.push({ url, auth, body: body as unknown as AppToolResultPayload });
        delivered.resolve();
        return new Response(JSON.stringify({ ok: true }), { status: 200 });
      }

      if (url.endsWith("/api/artifacts/storage/events")) {
        expect(auth).toBe("Bearer frame-handle-42");
        expect(body.frameGeneration).toBe(9);
        if (queuedPollEvents.length === 0) {
          await new Promise<void>((resolve) => {
            pollWaiter = resolve;
            init?.signal?.addEventListener("abort", () => resolve(), { once: true });
          });
        }
        if (init?.signal?.aborted) {
          throw new DOMException("Aborted", "AbortError");
        }
        const batch = queuedPollEvents.splice(0);
        pollSeq += batch.length;
        return new Response(JSON.stringify({ value: { seq: pollSeq, reset: false, events: batch } }), { status: 200 });
      }

      if (url.includes("/api/artifacts/storage/")) {
        expect(auth).toBe("Bearer frame-handle-42");
        const op = url.slice(url.lastIndexOf("/") + 1);
        const key = typeof body.key === "string" ? body.key : "";
        const expectedRev = typeof body.expectedRev === "number" ? body.expectedRev : undefined;

        if (op === "set") {
          setRequests.push(body);
          const cur = kv.get(key);
          const curRev = cur?.rev ?? 0;
          if (expectedRev !== undefined && expectedRev !== curRev) {
            let conflictKey: string | undefined;
            if (body.keepConflict === true) {
              conflictKey = `conflict/${key}/1735600001234`;
              kv.set(conflictKey, { value: String(body.value ?? ""), rev: 1 });
            }
            return new Response(
              JSON.stringify({
                code: "conflict",
                currentRev: curRev,
                ...(conflictKey ? { conflictKey } : {}),
              }),
              { status: 409 },
            );
          }
          const nextRev = curRev + 1;
          kv.set(key, { value: String(body.value ?? ""), rev: nextRev });
          return new Response(JSON.stringify({ value: { rev: nextRev }, rev: nextRev }), { status: 200 });
        }
        if (op === "getWithRev") {
          const cur = kv.get(key);
          return new Response(JSON.stringify({ value: cur ? { value: cur.value, rev: cur.rev } : null }), { status: 200 });
        }
        if (op === "keys") {
          const prefix = typeof body.prefix === "string" ? body.prefix : "";
          const keys = [...kv.keys()].filter((k) => (prefix ? k.startsWith(prefix) : true)).sort();
          return new Response(JSON.stringify({ value: keys }), { status: 200 });
        }
        if (op === "delete") {
          const cur = kv.get(key);
          const curRev = cur?.rev ?? 0;
          if (expectedRev !== undefined && expectedRev !== curRev) {
            return new Response(JSON.stringify({ code: "conflict", currentRev: curRev }), { status: 409 });
          }
          return new Response(JSON.stringify({ value: kv.delete(key) }), { status: 200 });
        }
      }

      return new Response(JSON.stringify({ code: "not_found", message: url }), { status: 404 });
    }) as unknown as typeof fetch;

    const rpcTransport: AppsHttpTransport = {
      base: "http://127.0.0.1:4242",
      token: "ui-secret-tok",
      fetcher,
    };

    const relay = new GoatAppToolRelay();

    // Before frame is mounted, app_tool_call immediately submits app_not_open.
    const closedReplies: AppToolResultPayload[] = [];
    await relay.dispatchToolCall(
      "page-1",
      { type: "app_tool_call", callId: "call-closed", appId: "goat-canvas", tool: "list_frames", args: {} },
      (payload) => {
        closedReplies.push(payload);
      },
    );
    expect(closedReplies).toEqual([
      {
        callId: "call-closed",
        ok: false,
        code: "app_not_open",
        message: "App frame is not open",
      },
    ]);

    const bootstrap = buildTestAppBootstrap();
    const appScript = `<script>
      (async function(){
        var events = [];
        window.goat.storage.onChange(function(ev){
          events.push(ev);
          parent.postMessage({ marker: 'kv-event', data: ev }, '*');
        });
        window.goat.tools.handle('read_selection', function(args) {
          return { selectedIds: ['frame_1'], includeMeta: Boolean(args.includeMeta) };
        });
        var r1 = await window.goat.storage.set('doc/hero', 'v1', { expectedRev: 0 });
        var r2 = await window.goat.storage.getWithRev('doc/hero');
        await window.goat.storage.set('other/key', 'x');
        var docKeys = await window.goat.storage.keys('doc/');
        var conflictErr = null;
        try {
          await window.goat.storage.set('doc/hero', 'stale', { expectedRev: 0, keepConflict: true });
        } catch (err) {
          conflictErr = err.message;
        }
        await window.goat.composer.attachChip({
          appId: 'goat-canvas',
          kind: 'frame',
          id: 'hero-1',
          label: 'Hero Frame',
          summary: '1440x900 desktop layout',
          meta: { layerCount: 12 }
        });
        parent.postMessage({ marker: 'phase1-done', data: { r1: r1, r2: r2, docKeys: docKeys, conflictErr: conflictErr } }, '*');
      })();
    </script>`;

    const iframe = sandboxed(bootstrap + appScript);
    const renewSession = vi.fn(async () => ({ bridgeHandle: "frame-handle-42", frameGeneration: 9 }));
    const detach = attachGoatAppBridge(iframe, {
      appId: "goat-canvas",
      pageId: "page-1",
      storageAllowed: true,
      composerChipAllowed: true,
      toolsAllowed: true,
      base: "http://127.0.0.1:4242",
      bridgeHandle: "handle-before-the-host-restarted",
      frameGeneration: 3,
      renewSession,
      fetcher,
      rpcTransport,
      toolRelay: relay,
    });

    const phase1Promise = waitForMarker("phase1-done");
    const kvEventPromise = waitForMarker("kv-event");
    document.body.append(iframe);

    const phase1 = (await phase1Promise) as {
      r1: { rev: number };
      r2: { value: string; rev: number };
      docKeys: string[];
      conflictErr: string;
    };
    expect(renewSession).toHaveBeenCalledTimes(1);
    expect(phase1.r1).toEqual({ rev: 1 });
    expect(phase1.r2).toEqual({ value: "v1", rev: 1 });
    expect(phase1.docKeys).toEqual(["doc/hero"]);
    expect(phase1.conflictErr).toBe("conflict");
    // Verify expectedRev: 0 is forwarded (never dropped as falsy) and keepConflict: true creates conflict copy on 409.
    expect(setRequests[0]).toEqual({ frameGeneration: 9, key: "doc/hero", value: "v1", expectedRev: 0 });
    expect(setRequests[2]).toEqual({
      frameGeneration: 9,
      key: "doc/hero",
      value: "stale",
      expectedRev: 0,
      keepConflict: true,
    });
    expect(kv.get("conflict/doc/hero/1735600001234")?.value).toBe("stale");

    const chips = getAppComposerChips("thread-canvas-1");
    expect(chips).toHaveLength(1);
    expect(formatAppComposerChipsForSend(chips)).toContain("[App Context: goat-canvas/frame:hero-1 — Hero Frame]");

    // Host long-poll delivers BOTH a kv_changed event AND a live app_tool_call!
    pushHostEvent({
      type: "kv_changed",
      key: "doc/hero",
      rev: 2,
      op: "set",
      source: "agent",
    });
    pushHostEvent({
      type: "app_tool_call",
      callId: "call-live-99",
      appId: "goat-canvas",
      tool: "read_selection",
      args: { includeMeta: true },
    });

    expect(await kvEventPromise).toEqual({
      key: "doc/hero",
      rev: 2,
      op: "set",
      source: "agent",
    });

    await delivered.promise;
    expect(toolResultsPosted).toHaveLength(1);
    expect(toolResultsPosted[0]).toEqual({
      url: "http://127.0.0.1:4242/api/apps/rpc/tool_result",
      auth: "Bearer ui-secret-tok",
      body: {
        callId: "call-live-99",
        ok: true,
        value: { selectedIds: ["frame_1"], includeMeta: true },
      },
    });

    detach();
    expect(relay.hasMountedFrame("goat-canvas")).toBe(false);
  });
});

const canvas = OFFICIAL_APPS_CATALOG[0].manifest;
const row = { id: "inbox", title: "Unread".repeat(25), subtitle: "View updates", badgeCount: 17, dotColor: "accent", payload: { page: 4 } };
const base = { permissions: canvas.permissions, source: { kind: "local_dir" }, installedAtMs: 0, updatedAtMs: 0 } as const;
const app = { ...base, bundleId: "canvas-A", manifest: { ...canvas, ui: { ...canvas.ui, sidebar: {
  action: { tool: canvas.mcp.tools[0].name, icon: "refresh", label: "Refresh" },
} } } };
const panel = { ...base, manifest: { ...canvas, id: "preview", ui: { ...canvas.ui,
  sidebar: { mode: "micro_frame" as const, entry: "panel.html", height: 450 },
} }, sidebarPinned: true };
/** An app says something only once its frame has loaded, which takes longer than the usual second on a busy machine. */
const FRAME_LOADS = { timeout: 10_000 };
const render = { renderUrl: "/api/artifacts/render/preview/index.html", frameGeneration: 1,
  capabilities: { storage: false, tools: false, composerChip: false } };

function mount() {
  const host = document.createElement("div");
  host.style.cssText = "width:168px;height:800px;display:flex;flex-direction:column";
  document.body.append(host);
  const root = createRoot(host);
  const button = (selector: string) => {
    const element = host.querySelector<HTMLButtonElement>(selector);
    if (!element) throw new Error(selector);
    return element;
  };
  return { host, root, button, close() {
    root.unmount();
    host.remove();
    goatAppsStore.reset();
    setAppsHttpTransportForTest(null);
  } };
}

it("publishes bounded rows from a real opaque app and opens the selected payload in the dock or tab", async () => {
  const { root, host, button, close } = mount();
  const ref = rightPanelThreadRef("side");
  let tab: string | undefined;
  const off = onOpenGoatAppsHub(id => { tab = id; });
  const calls: unknown[] = [];
  const payloads: unknown[] = [];
  const onMessage = (e: MessageEvent) => { if (e.data?.opened) payloads.push(e.data.opened); };
  window.addEventListener("message", onMessage);
  try {
    setAppsHttpTransportForTest({ base: location.origin, token: null, fetcher: async (url, init) => {
      if (String(url).endsWith("/list")) return Response.json({ apps: [app] });
      if (String(url).endsWith("/pin_rail")) {
        calls.push(JSON.parse(String(init?.body)));
        return Response.json({ app: { ...app, sidebarPinned: true } });
      }
      if (String(url).endsWith("/call_tool")) { calls.push(JSON.parse(String(init?.body))); return Response.json({ ok: true }); }
      if (String(url).endsWith("index.html")) return new Response(`<!doctype html><script>
        window.goat.sidebar.setItems([${JSON.stringify(row)},{id:'next',title:'Details',openSlot:'tab',badgeCount:0}]);
        window.goat.sidebar.onOpen(event=>parent.postMessage({opened:event},'*'));
      </script>`, { headers: { "Content-Type": "text/html" } });
      return Response.json({ ...render, app });
    } });
    await goatAppsStore.refresh();
    root.render(createElement(Fragment, null,
      createElement(SidebarApps, { threadId: "side" }), createElement(SidebarPin, { app }),
      createElement(GoatAppPages), createElement(GoatAppDockSurface, { appId: canvas.id, title: "", panelId: tabOf(canvas.id, "side"), visible: true })));
    await vi.waitFor(() => expect(goatAppsStore.getSnapshot().installed[0]?.sidebarItems).toHaveLength(2), FRAME_LOADS);
    expect(host.querySelector("[data-sidebar-apps]")).toBeNull();
    button("[data-sidebar-pin]").click();
    expect(calls.shift()).toEqual({ appId: canvas.id, slot: "sidebar", pinned: true });
    await vi.waitFor(() => expect(goatAppsStore.getSnapshot().installed[0]?.sidebarPinned).toBe(true));
    expect(goatAppsStore.getSnapshot().installed[0]?.sidebarItems).toHaveLength(2);
    const toggle = await vi.waitFor(() => button("[data-sidebar-apps] button"));
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    const width = toggle.parentElement?.offsetWidth;
    toggle.click();
    const first = await vi.waitFor(() => button("[data-sidebar-item=inbox]"));
    expect(first.textContent).toContain("17");
    expect(button("[data-sidebar-item=next]").textContent).toBe("Details");
    expect(toggle.parentElement?.offsetWidth).toBe(width);
    expect(first.scrollWidth).toBe(first.clientWidth);
    expect(host.querySelectorAll(".goat-sidebar-action")).toHaveLength(1);
    button(".goat-sidebar-action").click();
    expect(calls).toEqual([{ appId: canvas.id, tool: canvas.mcp.tools[0].name, args: {} }]);
    first.click();
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, ref)).toMatchObject({ isOpen: true, activeSurfaceId: "goat-app:goat-canvas" });
    await vi.waitFor(() => expect(payloads).toEqual([{ id: "inbox", payload: { page: 4 } }]));
    button("[data-sidebar-item=next]").click();
    expect(tab).toBe(canvas.id);
    expect(goatAppsStore.getSnapshot().activeTabId).toBe(canvas.id);
    toggle.click();
    await vi.waitFor(() => expect(host.querySelector("[data-sidebar-item]")).toBeNull());
    goatAppsStore.hostEvent({ type: "goat_apps.sidebar", appId: canvas.id, pinned: false });
    await vi.waitFor(() => expect(host.querySelector("[data-sidebar-apps]")).toBeNull());
  } finally {
    off();
    window.removeEventListener("message", onMessage);
    useRightPanelStore.getState().removeThread(ref);
    close();
  }
});

it("refuses generic and over-granted panels then recovers from an app error within the same 240px slot", async () => {
  const { root, host, button, close } = mount();
  const answers = [render, { ...render, slot: "sidebar", capabilities: {} },
    { ...render, slot: "sidebar", capabilities: { ...render.capabilities, tools: true } }];
  let documents = 0;
  let changes: Partial<InstalledGoatApp> = { revision: 1, permissions: { ...panel.permissions, network: true } };
  const themes: unknown[] = [];
  const onMessage = (e: MessageEvent) => { if (e.data?.themeSeen) themes.push(e.data.themeSeen); };
  window.addEventListener("message", onMessage);
  try {
    setAppsHttpTransportForTest({ base: location.origin, token: null, fetcher: async (url) => {
      if (String(url).endsWith("/list")) return Response.json({ apps: [{ ...panel, ...changes }, { ...app, sidebarPinned: true, sidebarItems: [row] }] });
      if (String(url).endsWith("/open")) return Response.json({ app: { ...panel, ...changes }, ...(answers.shift() ?? { ...render, slot: "sidebar" }) });
      if (String(url).endsWith("index.html")) return new Response(++documents === 1
        ? "<script>throw new Error('isolated panel failure')</script>"
        : "<script>new MutationObserver(()=>{parent.postMessage({themeSeen:document.documentElement.style.getPropertyValue('--fg-primary')},'*')}).observe(document.documentElement,{attributes:true})</script>",
        { headers: { "Content-Type": "text/html" } });
      return Response.json({});
    } });
    await goatAppsStore.refresh();
    root.render(createElement(SidebarApps, { threadId: "side" }));
    (await vi.waitFor(() => button("[data-sidebar-apps] button"))).click();
    for (const count of [0, 0, 0, 1]) {
      const reload = await vi.waitFor(() => button("[role=alert] button"), FRAME_LOADS);
      expect(documents).toBe(count);
      expect(reload.closest(".goat-sidebar-panel")?.clientHeight).toBe(240);
      expect(button("[data-sidebar-item=inbox]").isConnected).toBe(true);
      reload.click();
      await vi.waitFor(() => expect(reload.isConnected).toBe(false));
    }
    await vi.waitFor(() => expect(themes.length).toBeGreaterThan(0), FRAME_LOADS);
    const frame = host.querySelector("iframe");
    expect(frame?.getAttribute("sandbox")).toBe("allow-scripts");
    expect(frame?.clientHeight).toBe(240);
    // What a loaded page may reach stays with it, so a panel that lost the network goes at once. A new address can wait.
    changes = { ...changes, revision: 2, manifest: { ...panel.manifest, network: { allowlist: ["https://a.test"] } } };
    await goatAppsStore.refresh();
    expect(frame?.isConnected).toBe(true);
    changes = { revision: 3 };
    await goatAppsStore.refresh();
    await vi.waitFor(() => expect([frame?.isConnected, documents]).toEqual([false, 3]));
  } finally {
    window.removeEventListener("message", onMessage);
    close();
  }
});

it("imports a headless app from a folder, configures exact origins and offers no secret or webhook", async () => {
  const fake = new FakeHost(demoWorld());
  const sentinel = "must-stay-out-of-dom";
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const host = document.createElement("div");
  host.style.cssText = "width:100%;height:720px";
  document.body.append(host);
  const root = createRoot(host);
  const appId = "relay-kit";
  const manifest = { ...OFFICIAL_APPS_CATALOG[0].manifest, id: appId, name: "Fedi", ui: undefined,
    runtime: { remoteMcp: { url: "https://relay.test/mcp", auth: "oauth2" } },
    network: { allowlist: ["https://relay.test"] },
    secrets: [
      { slot: "signature", label: "Signature", target: "webhook_hmac", value: sentinel },
      { slot: "auth", label: "Access", target: "remote_mcp_bearer" },
      { slot: "process", label: "Sidecar", target: "sidecar_env" },
    ],
    webhooks: [{ id: "inbox", secretSlot: "signature" }] } as const;
  let app: InstalledGoatApp = { manifest, bundleId: "v2", permissions: { ...manifest.permissions, network: true },
    installedAtMs: 0, updatedAtMs: 0, source: { kind: "local_dir" } };
  const body = new Map<string, unknown>();
  const find = (selector: string) => vi.waitFor(() => {
    const el = host.querySelector<HTMLButtonElement>(selector);
    if (!el || el.matches(":disabled")) throw new Error(selector);
    return el;
  });
  const click = async (selector: string) => (await find(selector)).click();
  let supported = false;
  try {
    setAppsHttpTransportForTest({ base: "https://host.test", token: null, fetcher: async (url, options) => {
      const method = String(url).split("/").at(-1) ?? "";
      const input = JSON.parse(String(options?.body));
      body.set(method, input);
      if (method === "list") return Response.json({ apps: [] });
      if (method === "preview_local") return supported ? Response.json({ manifest, bundleId: app.bundleId })
        : Response.json({ code: "unsupported", message: "Local import unavailable" }, { status: 404 });
      if (method === "set_permissions") app = { ...app, permissions: { ...app.permissions, ...input.permissions } };
      return Response.json({ app });
    } });
    root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null },
      children: createElement(GoatAppsMode, { top: null, rail: null, activeThreadId: null, setUi: () => {}, wrapSidebar: node => node }) }));
    await click("[data-open-github-import]");
    await click("[data-import-mode=local_dir]");
    await userEvent.fill(await find("[data-import-folder]"), "/demo/relay");
    await click("[data-preview-import]");
    await vi.waitFor(() => expect(host.querySelector("[data-import-error]")?.textContent).toContain("Local import unavailable"));
    expect(host.querySelector("[data-confirm-import]:disabled")).toBeTruthy();
    supported = true;
    await click("[data-preview-import]");
    expect((await find("[data-import-preview] [data-app-unsupported]")).textContent).toContain("does not support remote servers, Vault secrets or webhooks");
    await click("[data-confirm-import]");
    await click("[data-toggle-permissions]");
    expect(body.get("install_local")).toEqual({ path: "/demo/relay", bundleId: "v2" });
    expect(host.querySelector("[data-installed-app]")?.textContent).toContain("Headless");
    expect(host.querySelector("[data-sidebar-app],[data-open-fulltab],[data-open-dock]")).toBeNull();
    expect((await find("[data-permission-toggle=owner]")).getAttribute("aria-checked")).toBe("mixed");
    await click("[data-permission-toggle=owner]");
    await vi.waitFor(() => expect(body.get("set_permissions")).toEqual({ appId, permissions: { localAgent: false, bots: false } }));
    await click("[data-permission-toggle=owner]");
    await vi.waitFor(() => expect(body.get("set_permissions")).toEqual({ appId, permissions: { localAgent: true, bots: true } }));
    expect((await find("[data-permission-toggle=externalAcp]")).getAttribute("aria-checked")).toBe("false");
    expect(host.querySelector("[data-bridge-network]")?.textContent).toContain("allowlist (1 domain)");
    await userEvent.fill(await find("[data-bridge-origins]"), "https://*.test/w");
    expect(host.querySelector("[data-bridge-save]:disabled")).toBeTruthy();
    await userEvent.fill(await find("[data-bridge-origins]"), "https://relay.test\nhttps://other.test");
    await click("[data-bridge-save]");
    expect(body.get("set_bridge")).toEqual({ appId, network: { allowlist: ["https://relay.test", "https://other.test"] }, remoteMcp: manifest.runtime.remoteMcp });
    expect(host.querySelector("[data-bridge-settings] [data-app-unsupported]")).not.toBeNull();
    expect(host.querySelector("[data-bridge-settings] select")).toBeNull();
    expect(host.textContent).not.toContain(sentinel);
    await click("[data-permission-toggle=network]");
    await vi.waitFor(() => expect(host.querySelector("[data-bridge-network]")?.textContent).toContain("Network: blocked"));
    expect(JSON.stringify([...body])).not.toContain(sentinel);
  } finally {
    root.unmount();
    client.close();
    host.remove();
    goatAppsStore.reset();
    setAppsHttpTransportForTest(null);
  }
});


it("shows five publishing apps before expanding and never exposes undeclared tools or stale rows", async () => {
  const { root, host, button, close } = mount();
  const apps = Array.from({ length: 6 }, (_, index) => ({
    ...app, sidebarPinned: true, sidebarItems: [row], manifest: { ...app.manifest, id: "feed" + index,
      mcp: { namespace: "feed", tools: [] } },
  }));
  try {
    await goatAppsStore.refresh({ base: location.origin, token: null, fetcher: async () => Response.json({ apps }) });
    root.render(createElement(SidebarApps, { threadId: null }));
    (await vi.waitFor(() => button("[data-sidebar-apps] button"))).click();
    const more = await vi.waitFor(() => button("[data-sidebar-apps] div button[aria-expanded]"));
    expect(host.querySelectorAll("[data-sidebar-item]")).toHaveLength(5);
    expect(host.querySelectorAll("button[aria-label*=Refresh]")).toHaveLength(0);
    more.click();
    await vi.waitFor(() => expect(host.querySelectorAll("[data-sidebar-item]")).toHaveLength(6));
    for (const feed of apps) goatAppsStore.hostEvent({ type: "goat_apps.sidebar", appId: feed.manifest.id, items: [] });
    await vi.waitFor(() => expect(host.querySelector("[data-sidebar-apps]")).toBeNull());
  } finally { close(); }
});

it("keeps an open page when someone else changes its app, until the person loads it again, but not one that lost an address", async () => {
  const { root, host, button, close } = mount();
  const closed: number[] = [];
  let generation = 0;
  let revision = 0;
  let isListed = true;
  let isOlderHost = false;
  let heldList: Promise<void> | undefined;
  let lost = Promise.withResolvers<void>();
  let installed: InstalledGoatApp = { ...app, revision };
  /** What the host has after the next change of the app. */
  const becomes = (next: InstalledGoatApp) => { installed = { ...next, revision: ++revision, ...(isOlderHost && { revision: undefined }) }; };
  let held: Promise<void> | undefined;
  try {
    setAppsHttpTransportForTest({ base: location.origin, token: null, fetcher: async (url, init) => {
      if (String(url).endsWith("/list")) {
        const answer = Response.json({ apps: isListed ? [installed] : [], ...(!isOlderHost && { revision }) });
        await heldList;
        return answer;
      }
      if (String(url).endsWith("/get")) return Response.json({ app: installed });
      if (/\/(pin_rail|set_permissions|install_local|update_sha|remix_local)$/.test(String(url))) {
        const answer = Response.json({ app: installed, remix: { active: false } });
        await held;
        return answer;
      }
      if (String(url).endsWith("/events")) {
        await lost.promise;
        lost = Promise.withResolvers();
        return Response.json({ code: "stale_frame" }, { status: 403 });
      }
      if (String(url).endsWith("/close")) { closed.push(JSON.parse(String(init?.body)).frameGeneration); return Response.json({}); }
      if (String(url).endsWith("index.html")) return new Response(
        `<textarea></textarea><script>goat.sidebar.setItems([{id:'row',title:'${installed.bundleId}'}]);
        onmessage=()=>parent.postMessage({marker:'typed',data:document.querySelector('textarea').value},'*');</script>`, { headers: { "Content-Type": "text/html" } });
      return Response.json({ ...render, frameGeneration: ++generation, ...(isOlderHost ? { bridgeHandle: "b" + generation, capabilities: { ...render.capabilities, storage: true } } : { app: installed }) });
    } });
    await goatAppsStore.refresh();
    const panelId = tabOf(canvas.id);
    function DockUtilityMenuHost() {
      const current = useGoatAppsState().installed.find((entry) => entry.manifest.id === canvas.id);
      if (!current) return null;
      return createElement(GoatAppUtilityMenu, {
        app: current,
        place: panelId,
        slot: "right_dock",
        onOpenPermissions: () => goatAppsStore.togglePermissionsOpen(appPageId(panelId, canvas.id)),
      });
    }
    root.render(createElement(Fragment, null, createElement(SidebarPin, { app }),
      createElement(DockUtilityMenuHost),
      createElement(GoatAppPages), createElement(GoatAppDockSurface, { appId: canvas.id, title: "", panelId, visible: true })));
    const title = () => goatAppsStore.getSnapshot().installed[0]?.sidebarItems?.[0]?.title;
    await vi.waitFor(() => expect(title()).toBe("canvas-A"), FRAME_LOADS);
    const notice = "[data-goat-app-changed] button";
    const clickMenuAction = async (action: "permissions" | "reload") => {
      button("[data-goat-app-overflow-trigger]").click();
      const item = await vi.waitFor(() => {
        const node = document.querySelector<HTMLElement>(`[data-goat-app-menu-action="${action}"]`);
        if (!node) throw new Error(action);
        return node;
      });
      item.click();
    };
    let open = host.querySelector("iframe")!;
    const type = (text: string) => userEvent.fill(page.frameLocator(page.elementLocator(open)).getByRole("textbox"), text);
    const typed = () => {
      const text = waitForMarker("typed");
      open.contentWindow!.postMessage("", "*");
      return text;
    };
    const change = (next: InstalledGoatApp) => { becomes(next); return goatAppsStore.refresh(); };
    /** Waits until one more page was opened and has taken the place of the open one. */
    const next = async () => {
      const number = Number(open.dataset.frameGeneration) + 1;
      open = await vi.waitFor(() => {
        const loaded = host.querySelector("iframe")!;
        expect(loaded.dataset).toMatchObject({ frameGeneration: String(number), shown: "true" });
        return loaded;
      }, FRAME_LOADS);
      expect(generation).toBe(number);
    };
    await type("not saved");
    // Changed by someone else: what was typed in the page stays until the person loads it again.
    await change({ ...app, bundleId: "canvas-B", manifest: { ...app.manifest, level: 2,
      runtime: { sidecar: { command: "node", args: [], idleTimeoutSecs: 60 } } } });
    await vi.waitFor(() => button(notice));
    // The person's own changes that do not ask about the page leave it there too.
    await clickMenuAction("permissions");
    await vi.waitFor(() => button("[data-permission-toggle=owner]"));
    const importAgain = () => goatAppsStore.install({ path: "/canvas", bundleId: "canvas-B", acceptSidecarConsent: true });
    const update = () => goatAppsStore.updateSha(canvas.id, "1".repeat(40));
    const resetRemix = () => goatAppsStore.toggleRemix(canvas.id, "reset");
    for (const own of ["[data-sidebar-pin]", "[data-permission-toggle=owner]", "[data-permission-toggle=externalAcp]", importAgain, update, resetRemix]) {
      const before = goatAppsStore.getSnapshot().installed[0];
      if (typeof own === "string") button(own).click();
      else expect(await own()).toMatchObject({ ok: true });
      await vi.waitFor(() => expect([goatAppsStore.getSnapshot().installed[0] === before, host.querySelector("button:disabled")]).toEqual([false, null]));
      expect([own, closed, await typed()]).toEqual([own, [], "not saved"]);
    }
    button(notice).click();
    await vi.waitFor(() => expect(title()).toBe("canvas-B"), FRAME_LOADS);
    expect(closed).toEqual([1]);
    await next();
    // A switch that asks loads the page again after a yes.
    const ask = vi.spyOn(window, "confirm").mockReturnValue(true);
    const turnStorage = (storage: boolean) => {
      becomes({ ...installed, permissions: { ...app.permissions, storage } });
      button("[data-permission-toggle=storage]").click();
    };
    turnStorage(false);
    await next();
    expect(ask).toHaveBeenCalledOnce();
    // The yes is not for what someone else changes later, also when it only brought back what the page was opened with.
    await type("still not saved");
    await change({ ...installed, permissions: app.permissions });
    await vi.waitFor(() => button(notice));
    turnStorage(false);
    await vi.waitFor(() => expect(host.querySelector(notice + ",button:disabled")).toBeNull());
    await change({ ...installed, bundleId: "canvas-C" });
    await vi.waitFor(() => button(notice));
    expect(await typed()).toBe("still not saved");
    // Nor is it for a page that the person opened before the answer came.
    const late = Promise.withResolvers<void>();
    held = late.promise;
    turnStorage(true);
    await goatAppsStore.refresh();
    button(notice).click();
    await next();
    await type("nor this");
    await change({ ...installed, bundleId: "canvas-D" });
    late.resolve();
    await vi.waitFor(() => expect(host.querySelector("button:disabled")).toBeNull());
    expect([await typed(), button(notice).isConnected]).toEqual(["nor this", true]);
    ask.mockRestore();
    // An address that someone else added waits for the person, whichever button loads the page again, and also when this
    // window has not heard of it. One that was taken away counts at once, and so does the network.
    const reach = (network: boolean, ...allowlist: string[]) => ({ ...installed, manifest: { ...app.manifest, network: { allowlist } }, permissions: { ...app.permissions, network } });
    await change(reach(true));
    (await vi.waitFor(() => button(notice))).click();
    await next();
    for (const [again, isKnown] of [["notice", true], ["reload", true], ["reload", false]] as const) {
      becomes(reach(true, "https://a.test"));
      if (isKnown) await goatAppsStore.refresh().then(() => vi.waitFor(() => button(notice)));
      expect(open.isConnected).toBe(true);
      if (again === "notice") button(notice).click();
      else await clickMenuAction("reload");
      await next();
      expect(goatAppsStore.getSnapshot().installed[0]?.revision).toBe(revision);
      if (isKnown) await change(reach(true));
      else {
        becomes(reach(true));
        await clickMenuAction("reload");
      }
      await next();
    }
    // An older host does not say what it opened a page with. There any other address loads the page again, also one that
    // was gone before the window got its next list.
    isOlderHost = true;
    await change(reach(true));
    const list = Promise.withResolvers<void>();
    heldList = list.promise;
    const overtaken = goatAppsStore.refresh();
    const again = async (act: () => unknown) => {
      const before = open;
      await act();
      open = await vi.waitFor(() => {
        const loaded = host.querySelector("iframe")!;
        expect([before.isConnected, loaded.dataset.frameGeneration, loaded.dataset.shown]).toEqual([false, String(generation), "true"]);
        return loaded;
      }, FRAME_LOADS);
    };
    becomes(reach(true, "https://a.test"));
    await again(() => clickMenuAction("reload"));
    list.resolve();
    await overtaken;
    for (const addresses of [[], ["https://a.test"], []]) await again(() => change(reach(true, ...addresses)));
    // Another order of the addresses can be all that is left of one that came and went. A page whose session ended is not
    // taken for the same one then.
    await again(() => change(reach(true, "https://a.test", "https://b.test")));
    becomes(reach(true, "https://b.test", "https://a.test"));
    await again(() => lost.resolve());
    isOlderHost = false;
    await change(reach(false));
    await next();
    // The host ends the page of an app that gets a server for its tools. The window has to say so, or nothing typed is saved.
    await change({ ...installed, manifest: { ...app.manifest, runtime: { ...app.manifest.runtime, remoteMcp: { url: "https://a.test/mcp", auth: "bearer_secret" } } } });
    (await vi.waitFor(() => button(notice))).click();
    await next();
    // A version without a page leaves the open one there too, in a tab as well, until the person lets it go.
    await type("nor that");
    goatAppsStore.openTab(canvas.id);
    await change({ ...installed, bundleId: "canvas-E", manifest: { ...installed.manifest, ui: undefined } });
    await vi.waitFor(() => button(notice));
    expect([await typed(), goatAppsStore.getSnapshot().activeTabId]).toEqual(["nor that", canvas.id]);
    button(notice).click();
    await vi.waitFor(() => expect([open.isConnected, button("[data-goat-app-missing]").textContent]).toEqual([false, expect.stringContaining("Headless")]));
    // It comes back by itself once the app has a page again, because nothing is open. Without its app it goes at once.
    await change({ ...installed, bundleId: "canvas-F", manifest: { ...installed.manifest, ui: app.manifest.ui } });
    await next();
    isListed = false;
    await change(installed);
    await vi.waitFor(() => expect([open.isConnected, goatAppsStore.getSnapshot().openTabIds]).toEqual([false, []]));
  } finally { close(); }
});
