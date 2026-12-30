// @vitest-environment jsdom
import { createElement, act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ProjectReadFileError, ThreadId } from "@goat2/contracts";
import type { HostClient } from "../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import { HostProvider } from "../host/HostProvider.tsx";
import { emptyState } from "../host/store.ts";
import {
  mintAssetResourceUrl,
  mintNativeAppIconUrl,
  mintSurfaceIconUrl,
  mintThreadAssetUrl,
  mintWorkspaceAssetUrl,
  resolveAssetDisplayUrl,
  resolveSafeWorkspaceRelativePath,
  resolveSafeAbsoluteMediaPath,
  sanitizeMediaUrl,
} from "./assetUrl.ts";
import { setHostedHttpSource } from "../hosted/hostedHttp.ts";
import { clearAssetUrlCache, getAssetUrlCacheSize, useAssetUrls, useAssetUrlState, useAssetUrlRefresh, withLocalMinimumLife } from "../assets/assetUrls.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { ChatMarkdownAssetImage, ChatMarkdownDirectMedia } from "../components/chat/ChatMarkdownMedia.tsx";
import { ExpandedImageDialog } from "../components/chat/ExpandedImageDialog.tsx";
import { buildExpandedImagePreview, type ExpandedImagePreview } from "../components/chat/ExpandedImagePreview.tsx";
import { TimelineThreadContext, TimelineWorkspaceContext } from "./threadContext.ts";
import { formatWorkspaceFileReadError } from "../files/fileReadError.ts";
import { workspaceMediaPreviewUrl } from "../components/files/filePreviewMode.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_LOCAL = EnvironmentId.make("goat2-local");
const FUTURE_EXP = 9_999_999_999_999;
const assetOk = (relativeUrl: string, expiresAt = FUTURE_EXP) => ({ ok: true as const, value: { assetUrl: { relativeUrl, expiresAt } } });

const makeSnapshot = (cards?: Record<string, unknown>, connection: HostSnapshot["connection"] = "open"): HostSnapshot =>
  ({ state: cards ? { ...emptyState(), cards } : emptyState(), connection, everConnected: true, disconnectCount: 0, fromCache: false, outbox: [], demo: null }) as unknown as HostSnapshot;

function makeClient(opts: {
  cards?: Record<string, unknown>;
  snapshot?: () => HostSnapshot;
  command?: (...args: never[]) => unknown;
  workspaceAssetUrl?: (...args: never[]) => unknown;
  subscribe?: (cb: () => void) => () => void;
} = {}): HostClient {
  const snap = opts.snapshot ?? (() => makeSnapshot(opts.cards));
  const command = opts.command ?? vi.fn(async () => ({ ok: false }));
  const workspaceAssetUrl = opts.workspaceAssetUrl ?? ((cwd: string, relativePath: string) => (command as (body: Record<string, unknown>) => unknown)({ type: "workspace_asset_url", cwd, relativePath }));
  return {
    command,
    workspaceAssetUrl,
    getSnapshot: snap,
    subscribe: opts.subscribe ?? (() => () => {}),
    setDocumentHidden: () => {},
  } as unknown as HostClient;
}

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  clearAssetUrlCache();
  document.body.innerHTML = "";
});

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return Object.assign(host, { rerender: (next: ReturnType<typeof createElement>) => act(() => root.render(next)) });
}

function renderWithHost(
  client: HostClient,
  node: ReturnType<typeof createElement>,
  opts: { threadId?: string | null; workspaceRoot?: string; now?: () => Date } = {},
) {
  let inner = node;
  if (opts.workspaceRoot !== undefined) inner = createElement(TimelineWorkspaceContext.Provider, { value: opts.workspaceRoot }, inner);
  if (opts.threadId !== undefined) inner = createElement(TimelineThreadContext.Provider, { value: opts.threadId }, inner);
  return render(createElement(HostProvider, { value: { client, now: opts.now ?? (() => new Date(0)), desktop: false, build: null } } as Parameters<typeof HostProvider>[0], inner));
}

async function flushMicrotasks(count = 2) {
  await act(async () => {
    for (let i = 0; i < count; i += 1) await Promise.resolve();
  });
}

const directMediaProps = (overrides: Record<string, unknown> = {}) => ({
  environmentId: ENV_LOCAL,
  uri: "https://example.com/chart.png",
  kind: "image" as const,
  alt: "Chart",
  copyMarkdown: undefined as string | undefined,
  standalone: true,
  ...overrides,
});

describe("assetUrl safety & minting", () => {
  it("validates absolute and home-relative media paths and refuses traversal and network paths", () => {
    for (const [input, expected] of [
      ["/data/./brain/shot.png?x=1", "/data/brain/shot.png"],
      ["C:\\data\\shot.png", "C:/data/shot.png"],
      ["~/a/shot.png", "~/a/shot.png"],
      ["/" + "a".repeat(513), "/" + "a".repeat(513)],
    ] as const) {
      expect(resolveSafeAbsoluteMediaPath(input), input).toBe(expected);
    }
    for (const path of ["../a", "/a/../b", "/a/%2e%2e/b", "/a/%2f", "/a/%5c", "/a/%00", "file:///a", "javascript:x", "~/../a", "//host/a", "\\\\server\\a", "\\\\?\\C:\\a", "\\\\.\\pipe\\x", "/", "C:/", "/" + "a".repeat(4097)]) {
      expect(resolveSafeAbsoluteMediaPath(path), path).toBeNull();
    }
  });

  it("mints an owned absolute media path with remote routing", async () => {
    const machine = { nodeId: "remote-1", name: "Remote" };
    const workspaceAssetUrl = vi.fn(async () => assetOk("/api/assets/remote", 42));
    const client = makeClient({ cards: { remote: { id: "t-remote", machine, effectiveCwd: "/repo" } }, workspaceAssetUrl });
    const result = await mintAssetResourceUrl(client, { _tag: "media-file", threadId: "t-remote" as never, path: "/data/shot.png" }, { threadId: "t-remote" });
    expect(result?.sourcePath).toBe("/data/shot.png");
    expect(workspaceAssetUrl).toHaveBeenCalledWith("/repo", "/data/shot.png", { threadId: "t-remote", machine });
    for (const [resource, ctx] of [
      [{ _tag: "media-file", threadId: "t-remote", path: "/data/shot.png", hostOnly: true }, { cwd: "/repo" }],
      [{ _tag: "media-file", threadId: "", path: "/data/shot.png" }, { cwd: "/repo" }],
      [{ _tag: "workspace-file", threadId: "t-remote", path: "/data/shot.png" }, { cwd: "/repo" }],
      [{ _tag: "draft-workspace-file", cwd: "/repo", path: "/data/shot.png" }, {}],
    ] as const) {
      expect(await mintAssetResourceUrl(client, resource as never, ctx)).toBeNull();
    }
    const collidingClient = makeClient({
      cards: { "t-other": { id: "t-other", effectiveCwd: "/repo" }, [threadKey("t-ctx", machine)]: { id: "t-ctx", machine, effectiveCwd: "/repo" } },
      workspaceAssetUrl,
    });
    expect(await mintAssetResourceUrl(collidingClient, { _tag: "media-file", threadId: "t-other" as never, path: "/data/shot.png" }, { threadId: threadKey("t-ctx", machine), cwd: "/repo" })).toBeNull();
    await mintAssetResourceUrl(client, { _tag: "media-file", threadId: "t-remote" as never, path: "/repo/shot.png" }, { cwd: "/repo" });
    expect(workspaceAssetUrl).toHaveBeenLastCalledWith("/repo", "shot.png", { threadId: "t-remote", machine });
  });

  it("binds scoped media to its owner even when another machine and this host share the id", async () => {
    const machine = { nodeId: "peer-a", name: "Remote" };
    const other = { nodeId: "peer-b", name: "Other" };
    const key = threadKey("same", machine);
    const workspaceAssetUrl = vi.fn(async () => assetOk("/api/assets/remote", 42));
    const client = makeClient({
      cards: {
        same: { id: "same", effectiveCwd: "/repo" },
        [threadKey("same", other)]: { id: "same", machine: other, effectiveCwd: "/repo" },
        [key]: { id: "same", machine, effectiveCwd: "/repo" },
        [threadKey("another", machine)]: { id: "another", machine, effectiveCwd: "/repo" },
        sibling: { id: "sibling", effectiveCwd: "/sibling" },
      },
      workspaceAssetUrl,
    });
    for (const id of [key, "same"]) {
      const path = "/sibling/shot.png";
      expect((await mintAssetResourceUrl(client, { _tag: "media-file", threadId: ThreadId.make(id), path }, { threadId: key }))?.sourcePath).toBe(path);
      expect(workspaceAssetUrl).toHaveBeenLastCalledWith("/repo", path, { threadId: "same", machine });
    }
    expect(workspaceAssetUrl).toHaveBeenCalledTimes(2);
  });

  it("refuses spoofed owners, missing remote cards and traversal before any mint", async () => {
    const machine = { nodeId: "peer-a", name: "Remote" };
    const other = { nodeId: "peer-b", name: "Other" };
    const key = threadKey("same", machine);
    const foreign = threadKey("same", other);
    const different = threadKey("another", machine);
    const missing = threadKey("same", { nodeId: "missing" });
    const workspaceAssetUrl = vi.fn(async () => ({ ok: false }));
    const client = makeClient({
      cards: {
        same: { id: "same", effectiveCwd: "/repo" },
        [key]: { id: "same", machine },
        [foreign]: { id: "same", machine: other },
        [different]: { id: "another", machine },
        [threadKey("another", other)]: { id: "another", machine: other },
      },
      workspaceAssetUrl,
    });
    for (const [ctx, id] of [
      [key, foreign], [key, different], [key, "another"], ["same", key],
      ["absent", key], [missing, "same"], [undefined, missing],
      ["another", "another"], [undefined, ":remote:malformed"],
    ] as const) {
      for (const path of ["/tmp/shot.png", "/repo/shot.png"]) {
        await mintAssetResourceUrl(client, { _tag: "media-file", threadId: ThreadId.make(id), path }, { threadId: ctx ?? null, cwd: "/repo" });
        expect(workspaceAssetUrl, JSON.stringify([ctx, id, path])).not.toHaveBeenCalled();
      }
    }
    for (const path of ["/tmp/../shot.png", "/tmp/%2e%2e/shot.png", "//server/shot.png"]) {
      expect(await mintAssetResourceUrl(client, { _tag: "media-file", threadId: ThreadId.make(key), path }, { threadId: key, cwd: "/repo" })).toBeNull();
    }
    expect(workspaceAssetUrl).not.toHaveBeenCalled();
  });

  it("does not let an inline resource replace the timeline owner", async () => {
    const machine = { nodeId: "peer-a", name: "Remote" };
    const other = { nodeId: "peer-b", name: "Other" };
    const key = threadKey("same", machine);
    const foreign = threadKey("same", other);
    const workspaceAssetUrl = vi.fn(async () => ({ ok: false }));
    const client = makeClient({ cards: { [key]: { id: "same", machine }, [foreign]: { id: "same", machine: other } }, workspaceAssetUrl });
    function Preview() {
      useAssetUrlState(ENV_LOCAL, { _tag: "media-file", threadId: ThreadId.make(foreign), path: "/tmp/shot.png" }, null, "/repo");
      return null;
    }
    await act(async () => { renderWithHost(client, createElement(Preview), { threadId: key }); });
    expect(workspaceAssetUrl).not.toHaveBeenCalled();
  });

  it("uses the card engine cwd when the host has no effective cwd", async () => {
    const workspaceAssetUrl = vi.fn(async () => assetOk("/api/assets/x", 42));
    const client = makeClient({ cards: { t: { id: "t", engine: { cwd: "/repo" } } }, workspaceAssetUrl });
    const result = await mintAssetResourceUrl(client, { _tag: "media-file", threadId: "t" as never, path: "/data/x.png" }, { cwd: null });
    expect(result?.sourcePath).toBe("/data/x.png");
    expect(workspaceAssetUrl).toHaveBeenCalledWith("/repo", "/data/x.png", { threadId: "t" });
  });

  it("allows safe media schemes and blocks javascript:, file:, vbscript:, protocol-relative, and html/svg data URLs", () => {
    for (const [url, kind] of [
      ["https://example.com/pic.png", undefined],
      ["http://127.0.0.1:4242/api/assets/abc", undefined],
      ["/api/assets/token123", undefined],
      ["blob:https://example.com/1234", undefined],
      ["data:image/png;base64,iVBORw0KGgo=", undefined],
      ["data:video/mp4;base64,AAAA", "video" as const],
    ] as const) {
      expect(sanitizeMediaUrl(url, kind), url).toBe(url);
    }
    for (const unsafe of [
      "//evil.com/x.png", "/\\evil.com/x.png", "\\/evil.com/x.png",
      "javascript:alert(1)", "  JaVaScRiPt:alert(1)", "vbscript:msgbox(1)", "file:///etc/passwd",
      "data:text/html,<script>alert(1)</script>", "data:image/svg+xml,<svg onload=alert(1)>", "https://example.com/a\nb.png",
    ]) {
      expect(sanitizeMediaUrl(unsafe), unsafe).toBeNull();
    }
  });

  it("normalizes workspace-relative paths and rejects encoded traversal, NUL bytes, malformed escapes, or URL schemes", () => {
    for (const [input, expected] of [
      ["docs/screens/home.png", "docs/screens/home.png"],
      ["./docs/shot.png#page=1", "docs/shot.png"],
      ["/repo/docs/shot.png", "docs/shot.png"],
      ["docs/my%20shot.png", "docs/my shot.png"],
    ] as const) {
      expect(resolveSafeWorkspaceRelativePath(input, "/repo"), input).toBe(expected);
    }
    for (const unsafe of [
      "../etc/passwd", "docs/../../secret.png", "%2e%2e/%2e%2e/etc/passwd", "..%2f..%2fetc%2fpasswd",
      "..%5c..%5cetc%5cpasswd", "foo%00.png", "bad%ZZ.png", "/repo/%2e%2e/etc/passwd", "/etc/passwd",
      "file:///repo/docs/shot.png", "file%3A///etc/passwd", "javascript:alert(1)",
    ]) {
      expect(resolveSafeWorkspaceRelativePath(unsafe, "/repo"), unsafe).toBeNull();
    }
  });

  it("mints thread attachment and workspace asset URLs via HostClient commands", async () => {
    const command = vi.fn(async (body: Record<string, unknown>) =>
      body.type === "create_asset_url" ? assetOk("/api/assets/att-1") : body.type === "workspace_asset_url" ? assetOk("/api/assets/ws-1") : { ok: false },
    );
    const fakeClient = makeClient({ command });
    expect((await mintThreadAssetUrl(fakeClient, "t-1", "a-1"))?.url).toContain("/api/assets/att-1");

    const ws = await mintWorkspaceAssetUrl(fakeClient, "/repo", "/repo/docs/shot.png");
    expect(ws?.url).toContain("/api/assets/ws-1");
    expect(ws?.sourcePath).toBe("docs/shot.png");
    expect(command).toHaveBeenCalledWith({ type: "workspace_asset_url", cwd: "/repo", relativePath: "docs/shot.png" });
    expect(await mintWorkspaceAssetUrl(fakeClient, "/repo", "../../etc/passwd")).toBeNull();

    const media = await mintAssetResourceUrl(fakeClient, { _tag: "media-file", threadId: "t-1" as never, path: "docs/shot.png" }, { threadId: "t-1", cwd: "/repo" });
    expect(media?.url).toContain("/api/assets/ws-1");
  });

  it("passes the remote card's machine with a thread workspace asset", async () => {
    const machine = { nodeId: "remote-1", name: "Remote" };
    const workspaceAssetUrl = vi.fn(async () => assetOk("/api/assets/remote"));
    const client = makeClient({ cards: { remote: { id: "t-remote", machine } }, workspaceAssetUrl });
    const result = await mintAssetResourceUrl(client, { _tag: "media-file", threadId: "t-remote" as never, path: "image.png" }, { threadId: "t-remote", cwd: "/repo" });
    expect(result?.url).toContain("/api/assets/remote");
    expect(workspaceAssetUrl).toHaveBeenCalledWith("/repo", "image.png", { threadId: "t-remote", machine });
  });

  it("BD-217: mints local media-file outside current thread cwd against another registered local workspace root", async () => {
    const workspaceAssetUrl = vi.fn(async (cwd: string, relPath: string) =>
      cwd === "/workspace/notes" && relPath === "captures/shot.png" ? assetOk("/api/assets/cross-project", 9_999_999) : { ok: false, code: "not_found" },
    );
    const client = makeClient({
      cards: { "t-goat": { id: "t-goat", engine: { cwd: "/workspace/app" } }, "t-notes": { id: "t-notes", engine: { cwd: "/workspace/notes" } } },
      workspaceAssetUrl,
    });
    const result = await mintAssetResourceUrl(client, { _tag: "media-file", threadId: "t-goat" as never, path: "/workspace/notes/captures/shot.png" }, { threadId: "t-goat", cwd: "/workspace/app" });
    expect(result?.url).toContain("/api/assets/cross-project");
    expect(workspaceAssetUrl).toHaveBeenCalledWith("/workspace/notes", "captures/shot.png", undefined);
  });
});

describe("ChatMarkdownDirectMedia & ExpandedImageDialog", () => {
  it("blocks unsafe URLs in ChatMarkdownDirectMedia and expands safe images on click", () => {
    const onExpand = vi.fn();
    const blockedHost = render(createElement(ChatMarkdownDirectMedia, directMediaProps({ uri: "javascript:alert(1)", alt: "evil", onImageExpand: onExpand })));
    expect(blockedHost.querySelector("img")).toBeNull();
    expect(blockedHost.textContent).toContain("Image unavailable: evil");

    cleanup?.();
    const okHost = render(createElement(ChatMarkdownDirectMedia, directMediaProps({ copyMarkdown: "![Chart](https://example.com/chart.png)", onImageExpand: onExpand })));
    expect(okHost.querySelector("img")?.getAttribute("src")).toBe("https://example.com/chart.png");
    const button = okHost.querySelector<HTMLButtonElement>("[data-markdown-image-expand]");
    expect(button).not.toBeNull();
    act(() => button!.click());
    expect(onExpand).toHaveBeenCalledWith({
      images: [{ src: "https://example.com/chart.png", name: "Chart", originalUrl: "https://example.com/chart.png" }],
      index: 0,
    });
  });

  it("renders ExpandedImageDialog lightbox with gallery navigation and sanitizes unsafe previews", () => {
    const preview: ExpandedImagePreview = {
      images: [{ src: "https://example.com/one.png", name: "one.png" }, { src: "https://example.com/two.png", name: "two.png" }],
      index: 0,
    };
    const onClose = vi.fn();
    render(createElement(ExpandedImageDialog, { preview, onClose }));

    const dialog = document.querySelector("[data-expanded-image-dialog]");
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain("one.png");
    expect(dialog?.querySelector("[data-expanded-image-counter]")?.textContent).toBe("1 / 2");
    expect(dialog?.querySelector("img")?.getAttribute("src")).toBe("https://example.com/one.png");

    const nextBtn = dialog?.querySelector<HTMLButtonElement>('button[aria-label="Next image"]');
    expect(nextBtn).not.toBeNull();
    act(() => nextBtn!.click());
    expect(dialog?.textContent).toContain("two.png");
    expect(dialog?.querySelector("img")?.getAttribute("src")).toBe("https://example.com/two.png");

    act(() => dialog?.querySelector<HTMLButtonElement>('button[aria-label="Close preview"]')!.click());
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(buildExpandedImagePreview([{ id: "bad", type: "image", name: "x.png", previewUrl: "file:///etc/passwd" }], "bad")).toBeNull();
  });

  it("resets ChatMarkdownDirectMedia failed state when uri prop changes", () => {
    const host = render(createElement(ChatMarkdownDirectMedia, directMediaProps({ uri: "https://example.com/broken.png", alt: "Photo" })));
    const img = host.querySelector("img");
    expect(img).not.toBeNull();
    act(() => { img!.dispatchEvent(new Event("error")); });
    expect(host.querySelector("img")).toBeNull();
    expect(host.textContent).toContain("Image unavailable: Photo");

    host.rerender(createElement(ChatMarkdownDirectMedia, directMediaProps({ uri: "https://example.com/recovered.png", alt: "Photo" })));
    expect(host.querySelector("img")?.getAttribute("src")).toBe("https://example.com/recovered.png");
  });

  it("refreshes rendered <img src> on Retry and prevents cancelled in-flight mints from poisoning cache on disconnect", async () => {
    let mintCounter = 0;
    let deferredResolve: ((val: unknown) => void) | null = null;
    const listeners = new Set<() => void>();
    let snapshot = makeSnapshot();
    const command = vi.fn((body: Record<string, unknown>) => {
      if (body.type !== "workspace_asset_url") return Promise.resolve({ ok: false });
      mintCounter += 1;
      if (body.relativePath === "docs/slow.png") return new Promise((resolve) => { deferredResolve = resolve; });
      return Promise.resolve(assetOk(`/api/assets/v${mintCounter}`));
    });
    const fakeClient = makeClient({
      command,
      snapshot: () => snapshot,
      subscribe: (cb) => { listeners.add(cb); return () => listeners.delete(cb); },
    });

    const resource = { _tag: "workspace-file" as const, threadId: "t-1" as never, path: "docs/chart.png" };
    const host = renderWithHost(fakeClient, createElement(ChatMarkdownAssetImage, { environmentId: ENV_LOCAL, resource, alt: "Chart", workspaceRoot: "/repo" }), { workspaceRoot: "/repo" });
    await flushMicrotasks();

    const firstImg = host.querySelector("img");
    expect(firstImg?.getAttribute("src")).toContain("/api/assets/v1");
    act(() => { firstImg!.dispatchEvent(new Event("error")); });
    const retryBtn = [...host.querySelectorAll("button")].find((b) => b.textContent === "Retry");
    expect(retryBtn).toBeDefined();
    await act(async () => { retryBtn!.click(); await Promise.resolve(); await Promise.resolve(); });
    expect(host.querySelector("img")?.getAttribute("src")).toContain("/api/assets/v2");

    cleanup?.();
    clearAssetUrlCache();
    expect(getAssetUrlCacheSize()).toBe(0);
    const slowResource = { _tag: "workspace-file" as const, threadId: "t-1" as never, path: "docs/slow.png" };
    renderWithHost(fakeClient, createElement(ChatMarkdownAssetImage, { environmentId: ENV_LOCAL, resource: slowResource, alt: "Slow", workspaceRoot: "/repo" }), { workspaceRoot: "/repo" });
    expect(deferredResolve).not.toBeNull();
    act(() => { snapshot = { ...snapshot, connection: "closed" }; for (const cb of listeners) cb(); });
    await act(async () => { deferredResolve!(assetOk("/api/assets/stale")); await Promise.resolve(); await Promise.resolve(); });
    expect(getAssetUrlCacheSize()).toBe(0);
  });

  it("handles capture-phase Escape with stopImmediatePropagation and guards blob URL revocation under StrictMode", () => {
    const revokeSpy = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
    const onClose = vi.fn();
    const bubbleEscape = vi.fn();
    window.addEventListener("keydown", bubbleEscape);
    try {
      const preview: ExpandedImagePreview = { images: [{ src: "blob:https://example.com/strict-1", name: "strict.png", ownsSrc: true }], index: 0 };
      render(createElement(StrictMode, null, createElement(ExpandedImageDialog, { preview, onClose })));
      expect(revokeSpy).not.toHaveBeenCalled();
      act(() => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", cancelable: true })); });
      expect(onClose).toHaveBeenCalledTimes(1);
      expect(bubbleEscape).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("keydown", bubbleEscape);
      revokeSpy.mockRestore();
    }
  });
});

describe("asset URL minted already stale by this clock", () => {
  it.each(["state", "list", "refresh"] as const)("scopes %s preview mints to the remote card when ids collide", async (hook) => {
    const machine = { nodeId: "remote-1", name: "Remote" };
    const remoteKey = threadKey("same", machine);
    const workspaceAssetUrl = vi.fn(async () => assetOk("/api/assets/remote"));
    const client = makeClient({ cards: { same: { id: "same" }, [remoteKey]: { id: "same", machine } }, workspaceAssetUrl });
    const resource = { _tag: "media-file" as const, threadId: "same" as never, path: "image.png" };
    const resources = [resource];
    const environmentId = EnvironmentId.make("remote-1");
    let refresh: () => Promise<string | null> = async () => null;
    function Probe() {
      if (hook === "state") useAssetUrlState(environmentId, resource, null, "/repo");
      if (hook === "list") useAssetUrls(environmentId, resources);
      if (hook === "refresh") refresh = useAssetUrlRefresh(environmentId, resource, "/repo");
      return null;
    }
    renderWithHost(client, createElement(Probe), { threadId: null, workspaceRoot: "/repo" });
    await act(async () => { if (hook === "refresh") await refresh(); else { await Promise.resolve(); await Promise.resolve(); } });
    expect(workspaceAssetUrl).toHaveBeenCalledWith("/repo", "image.png", { threadId: "same", machine });
  });

  it("shows it and mints once instead of looping", async () => {
    const staleExpiry = Date.now() - 3_600_000;
    const command = vi.fn(() => Promise.resolve(assetOk("/api/assets/old", staleExpiry)));
    const fakeClient = makeClient({ command });
    const resources = [{ _tag: "attachment" as const, attachmentId: "img-1" }];
    function Probe() {
      const [url] = useAssetUrls(ENV_LOCAL, resources);
      return createElement("span", null, url ?? "none");
    }
    const host = renderWithHost(fakeClient, createElement(Probe), { threadId: "t-1" });
    for (let i = 0; i < 20; i += 1) await act(async () => { await Promise.resolve(); });
    expect(host.textContent).toContain("/api/assets/old");
    expect(command).toHaveBeenCalledTimes(1);
  });

  it("leaves a fresh URL's expiry alone", () => {
    const now = 1_000_000;
    expect(withLocalMinimumLife({ url: "u", expiresAt: now + 300_000 }, now).expiresAt).toBe(now + 300_000);
    expect(withLocalMinimumLife({ url: "u", expiresAt: now - 5 }, now).expiresAt).toBe(now + 120_000);
  });
});

describe("native-app-icon asset URL resolution", () => {
  it("mints native-app-icon resources via native_app_icon_url and shares cache across threads", async () => {
    const command = vi.fn((body: Record<string, unknown>) =>
      Promise.resolve(body.type === "native_app_icon_url" ? assetOk("/api/assets/deadbeef/native-app-icon.png") : { ok: false }),
    );
    const fakeClient = makeClient({ command });

    const minted = await mintAssetResourceUrl(fakeClient, { _tag: "native-app-icon", app: { _tag: "app-path", path: "/Applications/Safari.app" } }, { threadId: null, cwd: null });
    expect(minted?.url).toContain("/api/assets/deadbeef/native-app-icon.png");
    expect(command).toHaveBeenCalledWith({ type: "native_app_icon_url", app: { _tag: "app-path", path: "/Applications/Safari.app" } });

    const resources = [{ _tag: "native-app-icon" as const, app: { _tag: "app-id" as const, appId: "com.apple.Safari" } }];
    function Probe({ threadId }: { readonly threadId: string }) {
      const [url] = useAssetUrls(ENV_LOCAL, resources);
      return createElement("span", { "data-thread": threadId }, url ?? "loading");
    }

    command.mockClear();
    const host = renderWithHost(
      fakeClient,
      createElement(
        "div",
        null,
        createElement(TimelineThreadContext.Provider, { value: "thread-a" }, createElement(Probe, { threadId: "a" })),
        createElement(TimelineThreadContext.Provider, { value: "thread-b" }, createElement(Probe, { threadId: "b" })),
      ),
    );
    await flushMicrotasks(6);
    expect(host.querySelector('[data-thread="a"]')?.textContent).toContain("/api/assets/deadbeef/native-app-icon.png");
    expect(host.querySelector('[data-thread="b"]')?.textContent).toContain("/api/assets/deadbeef/native-app-icon.png");
  });

  it("tunnels host-relative /api/assets/* mints through hostedHttp into blob: URLs on hosted web", async () => {
    let seq = 0;
    const fetched: string[] = [];
    vi.spyOn(URL, "createObjectURL").mockImplementation(() => `blob:https://nightly.app.trygoat.ai/hosted-${++seq}`);
    vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => undefined);
    const penFetch = vi.fn(async (input: RequestInfo | URL) => {
      fetched.push(String(input));
      return new Response(new Uint8Array([137, 80, 78, 71]), { status: 200, headers: { "Content-Type": "image/png" } });
    }) as unknown as typeof fetch;

    setHostedHttpSource(() => penFetch);
    try {
      expect(resolveAssetDisplayUrl("/api/assets/tok/icon.png")).toBeNull();
      expect(resolveAssetDisplayUrl("data:image/png;base64,iVBORw0KGgo=")).toBe("data:image/png;base64,iVBORw0KGgo=");

      const paths: Record<string, string> = {
        create_asset_url: "/api/assets/t1/pic.png",
        native_app_icon_url: "/api/assets/t2/app.png",
        surface_icon_url: "/api/assets/t3/site.png",
      };
      const fakeClient = makeClient({
        command: vi.fn(async (cmd: { type: string }) => (paths[cmd.type] ? assetOk(paths[cmd.type]!) : { ok: false })),
        workspaceAssetUrl: vi.fn(async () => assetOk("/api/assets/t4/shot.png")),
      });

      expect((await mintThreadAssetUrl(fakeClient, "thr-1", "att-1"))?.url).toBe("blob:https://nightly.app.trygoat.ai/hosted-1");
      expect((await mintWorkspaceAssetUrl(fakeClient, "/repo", "shot.png"))?.url).toBe("blob:https://nightly.app.trygoat.ai/hosted-2");
      expect((await mintNativeAppIconUrl(fakeClient, { _tag: "display-name", displayName: "Safari" }))?.url).toBe("blob:https://nightly.app.trygoat.ai/hosted-3");
      expect((await mintSurfaceIconUrl(fakeClient, "a".repeat(64)))?.url).toBe("blob:https://nightly.app.trygoat.ai/hosted-4");
      expect(fetched).toEqual([
        "http://goat2.pen/api/assets/t1/pic.png",
        "http://goat2.pen/api/assets/t4/shot.png",
        "http://goat2.pen/api/assets/t2/app.png",
        "http://goat2.pen/api/assets/t3/site.png",
      ]);
    } finally {
      setHostedHttpSource(null);
      vi.restoreAllMocks();
    }
  });

  it("strips raw pixel width overflow on table-cell images", () => {
    const host = render(
      createElement(ChatMarkdownDirectMedia, directMediaProps({
        environmentId: EnvironmentId.make("local"),
        uri: "https://example.com/stitched-sheet.png",
        alt: "Stitched sheet",
        copyMarkdown: "![Stitched sheet](https://example.com/stitched-sheet.png)",
        inTableCell: true,
        style: { width: 2400, height: "auto" },
      })),
    );
    const img = host.querySelector("img");
    expect(img).not.toBeNull();
    expect(img?.style.width).toBe("");
  });

  it("formats sensitive_path_blocked clearly and keeps blob:/data: preview URLs unmodified", () => {
    const err = new ProjectReadFileError({
      cwd: "/repo",
      relativePath: "/Users/alex/.ssh/id_ed25519",
      failure: "workspace_path_outside_root",
      cause: { code: "permission_denied", reason: "sensitive_path_blocked", message: "blocked" },
    });
    expect(formatWorkspaceFileReadError(err)).toBe("Access to credential and secret files is restricted.");
    expect(workspaceMediaPreviewUrl("blob:https://app.trygoat.ai/abc", "rev-1", "0-0")).toBe("blob:https://app.trygoat.ai/abc");
    expect(workspaceMediaPreviewUrl("data:image/png;base64,AAAA", "rev-1", "0-0")).toBe("data:image/png;base64,AAAA");
    expect(workspaceMediaPreviewUrl("http://127.0.0.1:4242/api/assets/tok/a.png", "rev-1", "0-0")).toBe(
      "http://127.0.0.1:4242/api/assets/tok/a.png?workspace-revision=rev-1&file-refresh=0-0",
    );
  });

  it("rejects active HTML/SVG MIME types fail-closed on hosted-web blob URLs", async () => {
    const createObjectURL = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:https://nightly.app.trygoat.ai/never");
    const penFetch = vi.fn<typeof fetch>().mockResolvedValue(new Response("<svg onload=alert(1)/>", { status: 200, headers: { "Content-Type": "image/svg+xml; charset=utf-8" } }));
    setHostedHttpSource(() => penFetch);
    try {
      const client = makeClient({ workspaceAssetUrl: vi.fn(async () => assetOk("/api/assets/tok456/icon.svg")) });
      expect(await mintWorkspaceAssetUrl(client, "/repo", "icon.svg")).toBeNull();
      expect(createObjectURL).not.toHaveBeenCalled();
    } finally {
      setHostedHttpSource(null);
      vi.restoreAllMocks();
    }
  });
});

it("shows a safe local image failure reason and replaces it on retry", async () => {
  const workspaceAssetUrl = vi.fn()
    .mockResolvedValueOnce({ ok: false, error: { reason: "deleted_on_disk", message: "private detail" } })
    .mockResolvedValueOnce({ ok: false, error: { reason: "workspace_path_outside_root", message: "private detail" } })
    .mockResolvedValueOnce({ ok: false, error: { reason: "private detail", message: "private detail" } })
    .mockResolvedValueOnce(assetOk("/api/assets/image", Number.MAX_SAFE_INTEGER));
  const host = renderWithHost(
    makeClient({ workspaceAssetUrl }),
    createElement(ChatMarkdownAssetImage, {
      environmentId: ENV_LOCAL,
      resource: { _tag: "media-file", threadId: ThreadId.make("local"), path: "C:/work/_images/photo.png" },
      alt: "Photo",
      workspaceRoot: "C:/work",
    }),
  );
  await act(async () => {});
  for (const reason of ["deleted_on_disk", "workspace_path_outside_root"]) {
    expect(host.textContent).toContain(formatWorkspaceFileReadError(reason));
    expect(host.textContent).not.toContain("private detail");
    await act(async () => host.querySelector("button")!.click());
  }
  expect(host.textContent).toContain("Image unavailable: Photo");
  expect(host.textContent).not.toContain("private detail");
  expect(host.textContent).not.toContain(formatWorkspaceFileReadError("workspace_path_outside_root"));
  await act(async () => host.querySelector("button")!.click());
  expect(host.querySelector("img")?.getAttribute("src")).toContain("/api/assets/image");
  expect(host.querySelector('[role="alert"]')).toBeNull();
});

it("tells a missing, restricted, oversized and non-image local file apart (#6025)", async () => {
  const reasons = ["deleted_on_disk", "workspace_path_outside_root", "too_large", "unsupported_media"];
  const workspaceAssetUrl = vi.fn();
  for (const reason of reasons) workspaceAssetUrl.mockResolvedValueOnce({ ok: false, error: { reason, message: "private detail" } });
  const host = renderWithHost(
    makeClient({ workspaceAssetUrl }),
    createElement(ChatMarkdownAssetImage, {
      environmentId: ENV_LOCAL,
      resource: { _tag: "media-file", threadId: ThreadId.make("local"), path: "/Users/me/Desktop/photo.png" },
      alt: "Photo",
      workspaceRoot: "/work",
    }),
  );
  await act(async () => {});
  const shown: string[] = [];
  for (const reason of reasons) {
    const alert = host.querySelector('[role="alert"]')!;
    expect(alert.textContent).toContain("Image unavailable: Photo");
    expect(alert.textContent).toContain(formatWorkspaceFileReadError(reason));
    expect(alert.textContent).not.toContain("private detail");
    expect(alert.textContent).not.toContain(reason);
    shown.push(alert.textContent ?? "");
    await act(async () => host.querySelector("button")!.click());
  }
  for (const [cwd, path] of workspaceAssetUrl.mock.calls) expect([cwd, path]).toEqual(["/work", "/Users/me/Desktop/photo.png"]);
  expect(workspaceAssetUrl.mock.calls.length).toBeGreaterThanOrEqual(reasons.length);
  expect(new Set(shown).size).toBe(reasons.length);
  expect(formatWorkspaceFileReadError("too_large")).toBe("This file is too large to display here.");
  expect(formatWorkspaceFileReadError("unsupported_media")).toBe(
    "This file is empty, in a format GOAT cannot show, or its contents do not match its extension.",
  );
});
