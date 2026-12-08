// GOAT Artifacts P1-D: the shell side of the storage bridge in a real Chromium, against sandboxed (opaque-origin) frames
// that speak the P1-C bootstrap's protocol: hello -> one MessageChannel port -> goat.storage calls carried to the host.
import { afterEach, describe, expect, it } from "vitest";
import type { ArtifactRender } from "@goat2/contracts-rs";
import { attachArtifactBridge, forwardStorageCall, readBridgeMessage, resolveRenderUrl, storageRequestBody } from "./ArtifactFrame.tsx";

const RENDER: ArtifactRender = {
  renderUrl: "/api/artifacts/render/t/index.html", expiresAt: 0, artifactId: "a", version: 1, versionId: "v", contentSha256: "x",
  frameGeneration: 7, capabilities: { storage: true }, bridgeHandle: "handle-secret",
};

/** A frame that says hello, takes the port and reports what comes back to its parent with a marker. */
const FRAME = "<script>var port=null;window.addEventListener('message',function(e){if(e.source!==parent)return;if(e.data&&e.data.type==='goat.bridge.port'&&e.ports[0]){port=e.ports[0];port.onmessage=function(m){parent.postMessage({marker:'reply',data:m.data},'*');};port.postMessage({type:'goat.storage',id:1,op:'set',args:{key:'k',value:'v'}});}});parent.postMessage({type:'goat.bridge.hello',bridges:['storage']},'*');</script>";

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

  it("gives no port to a document the frame navigated to after its first load", async () => {
    // An artifact may navigate its own frame; whatever loads second never reaches the bridge.
    let calls = 0;
    const fetcher = (async () => { calls += 1; return new Response("{}"); }) as unknown as typeof fetch;
    const iframe = sandboxed("<p>first document, no hello</p>");
    const detach = attachArtifactBridge(iframe, RENDER, "http://127.0.0.1:9", fetcher);
    const firstLoad = new Promise((resolve) => iframe.addEventListener("load", resolve, { once: true }));
    document.body.append(iframe);
    await firstLoad;
    const secondLoad = new Promise((resolve) => iframe.addEventListener("load", resolve, { once: true }));
    iframe.srcdoc = FRAME;
    await secondLoad;
    await new Promise((resolve) => setTimeout(resolve, 300));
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
