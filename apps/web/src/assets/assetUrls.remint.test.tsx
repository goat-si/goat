// @vitest-environment jsdom
// useAssetUrls (timeline user-message previews, work-row images, screen-cell thumbnails, preview pictures) must keep a
// mounted asset shown: mint it again when its cached URL goes stale (the host's one-hour asset token), and never let
// newer assets evict it from the bounded cache. Otherwise the row turns blank on the next cache write.
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { AssetResource, EnvironmentId } from "@goat2/contracts";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MintedAssetUrl } from "../timeline/assetUrl.ts";

const clock = vi.hoisted(() => ({ now: 1_800_000_000_000 }));
// total caps a mint cycle: past it the mock never answers, so a regression fails the test instead of hanging it.
const mints = vi.hoisted(() => ({ count: new Map<string, number>(), total: 0 }));
const client = vi.hoisted(() => ({ getSnapshot: () => ({ connection: "open" }), subscribe: () => () => {} }));

vi.mock("../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => client }));
vi.mock("../timeline/assetUrl.ts", () => ({
  mintAssetResourceUrl: async (_client: unknown, resource: { attachmentId: string }) => {
    mints.total += 1;
    if (mints.total > 2_000) return new Promise<never>(() => {});
    const n = (mints.count.get(resource.attachmentId) ?? 0) + 1;
    mints.count.set(resource.attachmentId, n);
    return { url: `https://assets.test/${resource.attachmentId}/${n}`, expiresAt: clock.now + 3_600_000 } satisfies MintedAssetUrl;
  },
}));

const { clearAssetUrlCache, getAssetUrlCacheSize, useAssetUrls } = await import("./assetUrls.ts");
const { noteIdleReclaimCandidate } = await import("../lib/idleMemoryReclaim.ts");

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENVIRONMENT = "goat2" as EnvironmentId;

function attachment(id: string): AssetResource {
  return { _tag: "attachment", threadId: "thread-1", attachmentId: id } as unknown as AssetResource;
}

const SHOWN = [attachment("shown")];
const NEWER = [attachment("newer")];
const MANY = Array.from({ length: 256 }, (_, index) => attachment(`other-${index}`));

let latest: ReadonlyArray<string | null> = [];
function ShownRow() {
  latest = useAssetUrls(ENVIRONMENT, SHOWN);
  return null;
}
function OtherRows({ resources }: { resources: ReadonlyArray<AssetResource> }) {
  useAssetUrls(ENVIRONMENT, resources);
  return null;
}

const roots: Root[] = [];
function mount(node: ReactNode): Root {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  roots.push(root);
  act(() => root.render(node));
  return root;
}

async function settle(): Promise<void> {
  for (let i = 0; i < 5; i += 1) await act(async () => {});
}

beforeEach(() => {
  vi.spyOn(Date, "now").mockImplementation(() => clock.now);
});

afterEach(() => {
  for (const root of roots.splice(0)) act(() => root.unmount());
  document.body.innerHTML = "";
  clearAssetUrlCache();
  mints.count.clear();
  mints.total = 0;
  latest = [];
  vi.restoreAllMocks();
});

describe("useAssetUrls keeps a mounted asset shown", () => {
  it("mints a mounted asset again after its URL expired and another asset is minted", async () => {
    mount(<ShownRow />);
    await settle();
    expect(latest).toEqual(["https://assets.test/shown/1"]);

    // The thread stays open past the host's one-hour token; a new screenshot arrives and is minted.
    clock.now += 3_600_000;
    mount(<OtherRows resources={NEWER} />);
    await settle();

    expect(latest).toEqual(["https://assets.test/shown/2"]);
  });

  it("keeps a mounted asset when more than the cache holds is minted after it", async () => {
    mount(<ShownRow />);
    await settle();
    expect(latest).toEqual(["https://assets.test/shown/1"]);

    // 256 newer assets (rows that scrolled past) fill the bounded cache; the shown one stays in it.
    const others = mount(<OtherRows resources={MANY} />);
    act(() => others.unmount());
    await settle();

    expect(latest).toEqual(["https://assets.test/shown/1"]);
    expect(mints.count.get("shown")).toBe(1);
  });

  it("gives back only what nothing on screen holds, and lets a mint in flight land", async () => {
    mount(<ShownRow />);
    const others = mount(<OtherRows resources={MANY} />);
    await settle();
    act(() => others.unmount());
    noteIdleReclaimCandidate("thread-switch");
    expect(getAssetUrlCacheSize()).toBeGreaterThan(1);
    mount(<OtherRows resources={NEWER} />);
    noteIdleReclaimCandidate("window-hidden");
    expect(getAssetUrlCacheSize()).toBe(1);
    await settle();
    expect(getAssetUrlCacheSize()).toBe(2);
    noteIdleReclaimCandidate("memory-watchdog");
    expect(getAssetUrlCacheSize()).toBe(2);
    expect(latest).toEqual(["https://assets.test/shown/1"]);
    expect([mints.count.get("shown"), mints.count.get("newer")]).toEqual([1, 1]);
  });

  it("mints each asset once when more assets than the cache holds stay mounted", async () => {
    mount(<ShownRow />);
    mount(<OtherRows resources={MANY} />);
    await settle();

    // 257 assets on screen: evicting one of them would make it mint again and evict the next, without end.
    expect(mints.total).toBe(257);
    expect(latest).toEqual(["https://assets.test/shown/1"]);
  });
});
