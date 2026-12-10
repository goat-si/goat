// @vitest-environment jsdom
// useAssetUrls (timeline user-message previews, work-row images, screen-cell thumbnails, preview pictures) must mint a
// mounted asset again when its cached URL goes stale or leaves the bounded cache: a row that stays on screen past the
// host's one-hour asset token, or behind more than 256 newer assets, otherwise turns blank on the next cache write.
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { AssetResource, EnvironmentId } from "@goat/contracts";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MintedAssetUrl } from "../goat2/timeline/assetUrl.ts";

const clock = vi.hoisted(() => ({ now: 1_800_000_000_000 }));
const mints = vi.hoisted(() => ({ count: new Map<string, number>() }));
const client = vi.hoisted(() => ({ getSnapshot: () => ({ connection: "open" }), subscribe: () => () => {} }));

vi.mock("../../../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => client }));
vi.mock("../goat2/timeline/assetUrl.ts", () => ({
  mintAssetResourceUrl: async (_client: unknown, resource: { attachmentId: string }) => {
    const n = (mints.count.get(resource.attachmentId) ?? 0) + 1;
    mints.count.set(resource.attachmentId, n);
    return { url: `https://assets.test/${resource.attachmentId}/${n}`, expiresAt: clock.now + 3_600_000 } satisfies MintedAssetUrl;
  },
}));

const { clearAssetUrlCache, useAssetUrls } = await import("./assetUrls.ts");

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

  it("mints a mounted asset again after newer assets evicted it from the cache", async () => {
    mount(<ShownRow />);
    await settle();
    expect(latest).toEqual(["https://assets.test/shown/1"]);

    // 256 newer assets (rows that scrolled past) push the shown one out of the bounded cache.
    const others = mount(<OtherRows resources={MANY} />);
    act(() => others.unmount());
    await settle();

    expect(latest).toEqual(["https://assets.test/shown/2"]);
  });
});
