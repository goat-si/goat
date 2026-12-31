// GOAT Artifacts P1-D: the shell side of the storage bridge in a real Chromium, against sandboxed (opaque-origin) frames
// that speak the P1-C bootstrap's protocol: the frame's hello carries a MessageChannel port it made; goat.storage calls
// on that port are carried to the host with the handle.
import { afterEach, describe, expect, it } from "vitest";
import type { ArtifactRender } from "@goat2/contracts-rs";
import { ArtifactAiSession } from "./ai/aiSession.ts";
import { attachArtifactBridge, forwardStorageCall, readBridgeMessage, resolveRenderUrl, storageRequestBody } from "./ArtifactFrame.tsx";
import { hostBootstrap } from "./testing/hostBootstrapTestHarness.ts";

const RENDER: ArtifactRender = {
  renderUrl: "/api/artifacts/render/t/index.html", expiresAt: 0, artifactId: "a", version: 1, versionId: "v", contentSha256: "x",
  frameGeneration: 7, capabilities: { storage: true }, bridgeHandle: "handle-secret",
};

/** A frame that says hello with its own port (as storage_bootstrap does), sends one set and reports the reply. */
const FRAME = helloFrame("k");
function helloFrame(key: string): string {
  return "<script>var ch=new MessageChannel();ch.port1.onmessage=function(m){if(m.data.id)parent.postMessage({marker:'reply',data:m.data},'*');};" +
    "parent.postMessage({type:'goat.bridge.hello',bridges:['storage']},'*',[ch.port2]);" +
    "ch.port1.postMessage({type:'goat.storage',id:1,op:'set',args:{key:'" + key + "',value:'v'}});</script>";
}

const frames: HTMLIFrameElement[] = [];
afterEach(() => { for (const f of frames.splice(0)) f.remove(); });

function sandboxed(html: string): HTMLIFrameElement {
  const iframe = document.createElement("iframe");
  iframe.setAttribute("sandbox", "allow-scripts");
  iframe.srcdoc = html;
  frames.push(iframe);
  return iframe;
}

function nextReply(): Promise<unknown> {
  return new Promise((resolve) => {
    const on = (e: MessageEvent) => { if (e.data && e.data.marker === "reply") { window.removeEventListener("message", on); resolve(e.data.data); } };
    window.addEventListener("message", on);
  });
}

describe("artifact storage bridge (shell side)", () => {
  it("answers only its own frame's hello and carries calls with the handle and frame generation", async () => {
    const calls: Array<{ url: string; init: RequestInit }> = [];
    const fetcher = (async (url: string, init: RequestInit) => {
      calls.push({ url, init });
      return new Response(JSON.stringify({ value: null }), { status: 200 });
    }) as unknown as typeof fetch;
    const ours = sandboxed(FRAME);
    const stranger = sandboxed(FRAME);
    const detach = attachArtifactBridge(ours, RENDER, "http://127.0.0.1:9", fetcher);
    const reply = nextReply();
    document.body.append(ours, stranger);
    expect(await reply).toEqual({ id: 1, ok: true, value: null });
    expect(calls).toHaveLength(1);
    expect(calls[0]?.url).toBe("http://127.0.0.1:9/api/artifacts/storage/set");
    expect(new Headers(calls[0]?.init.headers).get("authorization")).toBe("Bearer handle-secret");
    expect(JSON.parse(String(calls[0]?.init.body))).toEqual({ frameGeneration: 7, key: "k", value: "v" });
    detach();
  });

  it("never takes a hello from a document the frame navigated to, even one sent before that document's load", async () => {
    // Review r1 P1: an artifact navigates its own frame; the new document says hello before its load event fires.
    const keys: string[] = [];
    const fetcher = (async (_url: string, init: RequestInit) => {
      keys.push(String(JSON.parse(String(init.body)).key));
      return new Response("{}");
    }) as unknown as typeof fetch;
    const iframe = sandboxed(helloFrame("first"));
    const detach = attachArtifactBridge(iframe, RENDER, "http://127.0.0.1:9", fetcher);
    const firstHello = new Promise<void>((resolve) => {
      const on = (e: MessageEvent) => { if (e.data && e.data.type === "goat.bridge.hello") { window.removeEventListener("message", on); resolve(); } };
      window.addEventListener("message", on);
    });
    document.body.append(iframe);
    await firstHello;
    // Navigate before the first document's load: the second document's hello comes while no load has fired.
    iframe.srcdoc = helloFrame("second");
    await new Promise((resolve) => iframe.addEventListener("load", resolve, { once: true }));
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(keys.filter((k) => k === "second")).toEqual([]);
    detach();
  });

  it("decides on the first hello: one without a port gets nothing, and a later hello with a port is ignored", async () => {
    let calls = 0;
    const fetcher = (async () => { calls += 1; return new Response("{}"); }) as unknown as typeof fetch;
    const iframe = sandboxed("<script>parent.postMessage({type:'goat.bridge.hello',bridges:['storage']},'*');</script>" + FRAME.replace("<script>", "<script>setTimeout(function(){").replace("</script>", "},50);</script>"));
    const detach = attachArtifactBridge(iframe, RENDER, "http://127.0.0.1:9", fetcher);
    document.body.append(iframe);
    await new Promise((resolve) => setTimeout(resolve, 400));
    expect(calls).toBe(0);
    detach();
  });

  it("grants nothing without a handle or the storage capability", async () => {
    let calls = 0;
    const fetcher = (async () => { calls += 1; return new Response("{}"); }) as unknown as typeof fetch;
    const iframe = sandboxed(FRAME);
    const detach = attachArtifactBridge(iframe, { ...RENDER, capabilities: { storage: false }, bridgeHandle: undefined } as unknown as ArtifactRender, "http://127.0.0.1:9", fetcher);
    document.body.append(iframe);
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(calls).toBe(0);
    detach();
  });

  it("reads only well-formed storage calls and sends only the fields the route reads", () => {
    expect(readBridgeMessage({ type: "goat.storage", id: 1, op: "drop_table", args: {} })).toBeNull();
    expect(readBridgeMessage({ type: "goat.storage", id: "1", op: "get", args: {} })).toBeNull();
    const msg = readBridgeMessage({ type: "goat.storage", id: 2, op: "keys", args: { key: "k", extra: 1 } });
    expect(msg && storageRequestBody(msg, 3)).toEqual({ frameGeneration: 3 });
  });

  it("refuses non-http render URLs and maps host refusals to their codes", async () => {
    expect(resolveRenderUrl("javascript:alert(1)", "http://h")).toBeNull();
    expect(resolveRenderUrl("/api/artifacts/render/t/index.html", "http://h:1")).toBe("http://h:1/api/artifacts/render/t/index.html");
    const refuse = (async () => new Response(JSON.stringify({ code: "stale_frame" }), { status: 403 })) as unknown as typeof fetch;
    const msg = readBridgeMessage({ type: "goat.storage", id: 1, op: "get", args: { key: "k" } });
    expect(msg && await forwardStorageCall(refuse, "http://h", "x", 1, msg)).toEqual({ ok: false, code: "stale_frame" });
    expect(msg && await forwardStorageCall(refuse, null, "x", 1, msg)).toEqual({ ok: false, code: "storage_unavailable" });
  });
});

describe("the host's own bootstrap against the shell", () => {
  const staleWrite = "<script>window.goat.storage.set('k','mine',{expectedRev:1,keepConflict:true}).then(function(){return 'overwritten';}," +
    "function(e){return e.message+' '+e.conflictKey;}).then(function(v){parent.postMessage({marker:'reply',data:v},'*');});</script>";

  it.each([
    [{ code: "conflict", conflictKey: "conflict/k/5" }, "conflict conflict/k/5"],
    [{ code: "conflict_not_kept" }, "conflict_not_kept undefined"],
  ])("tells the page whether its refused value was kept", async (refusal, seen) => {
    const fetcher = (async () => new Response(JSON.stringify(refusal), { status: 409 })) as unknown as typeof fetch;
    const iframe = sandboxed(hostBootstrap(window.location.origin) + staleWrite);
    const detach = attachArtifactBridge(iframe, RENDER, "http://127.0.0.1:9", fetcher);
    const reply = nextReply();
    document.body.append(iframe);
    expect(await reply).toBe(seen);
    detach();
  });

  it("sends no write with a revision to a window from before revisions, which would drop it", async () => {
    const sent: unknown[] = [];
    const old = (event: MessageEvent) => {
      const port = event.data?.type === "goat.bridge.hello" ? event.ports[0] : undefined;
      if (port) port.onmessage = ({ data }) => { sent.push(data); port.postMessage({ id: data.id, ok: true, value: null }); };
    };
    window.addEventListener("message", old);
    const iframe = sandboxed(hostBootstrap(window.location.origin).replace("},10000)", "},50)") + staleWrite);
    const reply = nextReply();
    document.body.append(iframe);
    expect(await reply).toBe("revisions_unsupported undefined");
    expect(sent).toEqual([]);
    window.removeEventListener("message", old);
  });

  it("window.goat.storage round-trips through the shell with the handle", async () => {
    const calls: Array<{ url: string; body: unknown }> = [];
    const fetcher = (async (url: string, init: RequestInit) => {
      calls.push({ url, body: JSON.parse(String(init.body)) });
      return new Response(JSON.stringify({ value: url.endsWith("/get") ? "stored" : null }), { status: 200 });
    }) as unknown as typeof fetch;
    const script = hostBootstrap(window.location.origin);
    expect(script.startsWith("<script>(function(){")).toBe(true);
    const iframe = sandboxed(script + "<script>window.goat.storage.set('k','v').then(function(){return window.goat.storage.get('k');}).then(function(v){parent.postMessage({marker:'reply',data:v},'*');},function(e){parent.postMessage({marker:'reply',data:'error:'+e.message},'*');});</script>");
    const detach = attachArtifactBridge(iframe, RENDER, "http://127.0.0.1:9", fetcher);
    const reply = nextReply();
    document.body.append(iframe);
    expect(await reply).toBe("stored");
    expect(calls.map((c) => c.url)).toEqual(["http://127.0.0.1:9/api/artifacts/storage/set", "http://127.0.0.1:9/api/artifacts/storage/get"]);
    expect(calls[1]?.body).toEqual({ frameGeneration: 7, key: "k" });
    detach();
  });

  it("window.goat.ai asks through the shell, which keeps the handle and a person's operations", async () => {
    const calls: Array<{ url: string; body: unknown }> = [];
    const fetcher = (async (url: string, init: RequestInit) => {
      calls.push({ url, body: JSON.parse(String(init.body)) });
      return new Response(JSON.stringify({ value: url.endsWith("/json") ? { n: 4 } : null }), { status: 200 });
    }) as unknown as typeof fetch;
    const render = { ...RENDER, capabilities: { storage: false, ai: true } };
    const script = hostBootstrap(window.location.origin, ["ai"]);
    // The page also tries to allow itself on a port of its own making and to read the handle.
    const iframe = sandboxed(script + "<script>var own=new MessageChannel();parent.postMessage({type:'goat.bridge.hello',bridges:['ai']},'*',[own.port2]);own.port1.postMessage({type:'goat.ai',id:1,op:'allow',args:{}});" +
      "window.goat.ai.json('p',{type:'object'}).then(function(v){parent.postMessage({marker:'reply',data:{v:v,storage:typeof window.goat.storage,keys:Object.keys(window.goat.ai)}},'*');},function(e){parent.postMessage({marker:'reply',data:'error:'+e.message},'*');});</script>");
    const detach = attachArtifactBridge(iframe, render, "http://127.0.0.1:9", fetcher, 1, new ArtifactAiSession(fetcher, "http://127.0.0.1:9", render));
    const reply = nextReply();
    document.body.append(iframe);
    expect(await reply).toEqual({ v: { n: 4 }, storage: "undefined", keys: ["complete", "json", "limits"] });
    expect(calls[0]).toEqual({ url: "http://127.0.0.1:9/api/artifacts/ai/json", body: { frameGeneration: 7, prompt: "p", schema: { type: "object" } } });
    expect(calls.filter((call) => call.url.endsWith("/allow"))).toEqual([]);
    detach();
  });
});
