// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { AssetResource, EnvironmentId } from "@goat/contracts";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MintedAssetUrl } from "../goat2/timeline/assetUrl.ts";

const mint = vi.hoisted(() => ({ pending: null as ((value: MintedAssetUrl | null) => void) | null }));
const client = vi.hoisted(() => ({ getSnapshot: () => ({ connection: "open" }), subscribe: () => () => {} }));

vi.mock("../../../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => client }));
vi.mock("../goat2/timeline/assetUrl.ts", () => ({
  mintAssetResourceUrl: () => new Promise<MintedAssetUrl | null>((resolve) => { mint.pending = resolve; }),
}));

const { clearAssetUrlCache, useAssetUrlRefresh } = await import("./assetUrls.ts");

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENVIRONMENT = "goat2" as EnvironmentId;
const RESOURCE = { _tag: "attachment", threadId: "thread-1", attachmentId: "a-1" } as unknown as AssetResource;

let root: Root | null = null;
let container: HTMLDivElement | null = null;
let refresh: (() => Promise<string | null>) | null = null;

function RefreshProbe() {
  refresh = useAssetUrlRefresh(ENVIRONMENT, RESOURCE);
  return null;
}

afterEach(() => {
  if (root) act(() => root?.unmount());
  root = null;
  container?.remove();
  container = null;
  refresh = null;
  mint.pending = null;
  clearAssetUrlCache();
});

describe("useAssetUrlRefresh", () => {
  // Under the unit-compiled project: the epoch snapshot taken when the mint starts must survive compilation, so a mint
  // that finishes after the cache was cleared (a disconnect) is dropped instead of written into the new epoch.
  it("drops a mint that finishes after the cache was cleared", async () => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    act(() => root?.render(<RefreshProbe />));
    const pending = refresh?.();
    expect(mint.pending).not.toBeNull();
    clearAssetUrlCache();
    mint.pending?.({ url: "https://assets.test/late", expiresAt: Date.now() + 600_000 } as MintedAssetUrl);
    await expect(pending).resolves.toBeNull();
  });
});
