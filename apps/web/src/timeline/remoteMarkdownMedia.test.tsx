// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { V1BotMarkdown } from "../BotMarkdown.tsx";
import { clearAssetUrlCache } from "../assets/assetUrls.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { ExpandedImageDialog } from "../deferredExpandedImageDialog.ts";
import { webT } from "../i18n/index.ts";
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { emptyState } from "../host/store.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry.ts";
import { installTimelineHost } from "./hostItems.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const machine = { nodeId: "peer-a", name: "Remote" };
const key = threadKey("same", machine);
let cleanup: (() => void) | undefined;

afterEach(() => {
  cleanup?.();
  clearAssetUrlCache();
  vi.restoreAllMocks();
});

async function mount(text: string, reason?: string) {
  const cards = {
    same: { id: "same", effectiveCwd: "/local" },
    [key]: { id: "same", machine, effectiveCwd: "/repo" },
    sibling: { id: "sibling", effectiveCwd: "/sibling" },
  };
  const snapshot = { connection: "open", state: { ...emptyState(), cards } };
  const workspaceAssetUrl = vi.fn(async () => reason
    ? { ok: false, error: { reason, code: reason === "deleted_on_disk" ? "not_found" : "permission_denied", message: "Refused" } }
    : { ok: true, value: { assetUrl: { relativeUrl: "/api/assets/peer/shot.png", expiresAt: Date.now() + 300_000 } } });
  const client = {
    getSnapshot: () => snapshot, subscribe: () => () => {}, workspaceAssetUrl,
    threadPullRequest: async () => ({ ok: true, value: {} }), setDocumentHidden: () => {}, watchForgeCapability: () => () => {},
  } as unknown as HostClient;
  const uninstall = installTimelineHost(client);
  const toast = vi.spyOn(toastManager, "add");
  const box = document.createElement("div");
  document.body.append(box);
  const root = createRoot(box);
  cleanup = () => {
    act(() => root.unmount());
    uninstall();
    box.remove();
  };
  await act(async () => root.render(
    <AppAtomRegistryProvider>
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <V1BotMarkdown text={text} threadId={key} cwd="/repo" />
      </HostProvider>
    </AppAtomRegistryProvider>,
  ));
  return { box, workspaceAssetUrl, toast };
}

for (const path of ["/tmp/preview/hero-dark.png", "/sibling/public/home.png"]) {
  it(`renders inline media from ${path} on the owning peer`, async () => {
    const { box, workspaceAssetUrl } = await mount(`![preview](${path})`);
    expect(workspaceAssetUrl).toHaveBeenCalledWith("/repo", path, { threadId: "same", machine });
    expect(box.querySelector("img")?.src).toContain("/api/assets/peer/shot.png");
  });

  it(`opens a clicked file link to ${path} in the lightbox`, async () => {
    await ExpandedImageDialog.preload();
    const { box, workspaceAssetUrl, toast } = await mount(`[preview](file://${path})`);
    expect(workspaceAssetUrl).not.toHaveBeenCalled();
    await act(async () => box.querySelector<HTMLElement>("button[data-markdown-file-link]")!.click());
    expect(workspaceAssetUrl).toHaveBeenCalledWith("/repo", path, { threadId: "same", machine });
    expect(document.querySelector<HTMLImageElement>("[data-expanded-image-stage] img")?.src).toContain("/api/assets/peer/shot.png");
    expect(toast).not.toHaveBeenCalled();
  });
}

it.each([
  ["/tmp/.ssh/key.png", "sensitive_path_blocked", "files.readError.sensitive"],
  ["/tmp/.env.png", "sensitive_path_blocked", "files.readError.sensitive"],
  ["/tmp/missing.png", "deleted_on_disk", "files.readError.notFound"],
  ["/tmp/blocked.png", "workspace_path_outside_root", "files.readError.restricted"],
] as const)("keeps the owner refusal for %s without retrying locally", async (path, reason, message) => {
  const { box, workspaceAssetUrl, toast } = await mount(`[preview](file://${path})`, reason);
  await act(async () => box.querySelector<HTMLElement>("button[data-markdown-file-link]")!.click());
  expect(workspaceAssetUrl).toHaveBeenCalledTimes(1);
  expect(workspaceAssetUrl).toHaveBeenCalledWith("/repo", path, { threadId: "same", machine });
  expect(document.querySelector("[data-expanded-image-dialog]")).toBeNull();
  expect(toast).toHaveBeenCalledWith(expect.objectContaining({
    title: "Media unavailable", description: webT(message),
  }));
});
