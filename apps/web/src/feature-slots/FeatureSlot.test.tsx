// @vitest-environment jsdom
// P15-10 slot host: a registered feature renders in its slot, filtered by surface and condition; a feature that requires
// host capabilities or a contracts version waits for the host's first status and then renders, or shows the localized
// host-too-old notice and never loads its chunk.
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostFrame } from "@goat2/contracts-rs";
import type { TimelineItemSlotProps, WebFeatureManifest, WebFeatureModule } from "../feature-sdk/slots.ts";
import { setWebLocaleForTest, t } from "../i18n/index.ts";

type HostStatus = Extract<HostFrame, { type: "host_status" }>;

const fixtures = vi.hoisted(() => {
  const loads: string[] = [];
  type Event = "status" | "error" | "reset";
  const listeners = new Set<(status: unknown, event: Event) => void>();
  let status: unknown = null;
  let event: Event = "reset";
  const client = {
    watchHostStatus(cb: (status: unknown, event: Event) => void) {
      listeners.add(cb);
      cb(status, event);
      return () => listeners.delete(cb);
    },
  };
  const push = (next: unknown, nextEvent: Event = next === null ? "reset" : "status") => {
    status = next;
    event = nextEvent;
    for (const cb of [...listeners]) cb(next, nextEvent);
  };
  return { loads, client, push, reset: () => { status = null; event = "reset"; listeners.clear(); loads.length = 0; } };
});

function SampleCard({ row }: TimelineItemSlotProps) {
  sampleRenders.push(row.id);
  return createElement("p", { "data-sample-card": "" }, "sample card " + row.id);
}

function module(slot: keyof WebFeatureModule["slots"], component: unknown): Promise<{ default: WebFeatureModule }> {
  return Promise.resolve({ default: { slots: { [slot]: component } } as WebFeatureModule });
}

const SAMPLE: WebFeatureManifest = {
  id: "goat.sample",
  manifestVersion: 1,
  requires: { hostCapabilities: ["artifacts"], contractsMin: 1 },
  surfaces: { desktop: true, web: true },
  slots: [{ slot: "timeline.itemRenderer", when: "item=sample-card" }],
  load: () => {
    fixtures.loads.push("goat.sample");
    return module("timeline.itemRenderer", SampleCard);
  },
  budget: { entryBytes: 0, chunkGzipMax: 1000, idleTimers: 0 },
};

const sampleRenders: string[] = [];

const FREE: WebFeatureManifest = {
  ...SAMPLE,
  id: "goat.free",
  requires: { hostCapabilities: [], contractsMin: 0 },
  slots: [{ slot: "timeline.itemRenderer", when: "item=free-card" }],
  load: () => {
    fixtures.loads.push("goat.free");
    return module("timeline.itemRenderer", () => createElement("p", { "data-free-card": "" }, "free card"));
  },
};

const PHONE_ONLY: WebFeatureManifest = { ...FREE, id: "goat.phone-only", surfaces: { mobile: true } };

vi.mock("./featureIndex.gen.ts", () => ({ FEATURE_MANIFESTS: [FREE, PHONE_ONLY, SAMPLE] }));
vi.mock("../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => fixtures.client }));

const { FeatureSlotHost } = await import("./FeatureSlotHost.tsx");
const { hostHelloOf } = await import("./hostHello.ts");

let root: Root | null = null;
let container: HTMLElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
  fixtures.reset();
  sampleRenders.length = 0;
  setWebLocaleForTest("en");
});

const row = { id: "row-1", kind: "work" } as unknown as TimelineItemSlotProps["row"];

async function render(item: string, extra: { readonly loaded?: ReactNode } = {}) {
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () => {
    root?.render(
      createElement(FeatureSlotHost, {
        slot: "timeline.itemRenderer",
        context: { item },
        pending: createElement("span", { "data-pending": "" }),
        props: { row, environmentId: "env" as never, conversationThreadId: undefined, awaitingUser: false, onSendAppMessage: undefined, onFullscreenChange: () => undefined },
        ...extra,
      }),
    );
  });
  return container;
}

async function settle() {
  for (let i = 0; i < 5; i++) await act(async () => { await Promise.resolve(); });
}

function status(fields: Partial<HostStatus>): HostStatus {
  return { type: "host_status", subId: "s", ...fields } as HostStatus;
}

describe("feature slot host", () => {
  it("renders a feature that requires nothing without waiting for the host, with its loaded marker", async () => {
    const view = await render("free-card", { loaded: createElement("i", { "data-loaded": "" }) });
    await settle();
    expect(view.querySelector("[data-free-card]")?.textContent).toBe("free card");
    expect(view.querySelector("[data-loaded]")).not.toBeNull();
    expect(fixtures.loads).toEqual(["goat.free"]);
  });

  it("renders nothing for a condition no registration matches, or a surface the feature does not ship on", async () => {
    const view = await render("other-card");
    await settle();
    expect(view.innerHTML).toBe("");
    expect(fixtures.loads).toEqual([]);
  });

  it("keeps a gated feature pending until the host's first status, without loading it", async () => {
    const view = await render("sample-card");
    await settle();
    expect(view.querySelector("[data-pending]")).not.toBeNull();
    expect(fixtures.loads).toEqual([]);
  });

  it("shows the localized host-too-old notice when a required capability is absent", async () => {
    fixtures.push(status({ contractsVersion: 1, forge: true }));
    const view = await render("sample-card");
    await settle();
    const notice = view.querySelector("[data-feature-host-too-old='goat.sample']");
    expect(notice?.getAttribute("data-missing-capabilities")).toBe("artifacts");
    expect(notice?.textContent).toContain(t("featureSlots.hostTooOld.title"));
    expect(notice?.textContent).toContain("This needs a newer GOAT host");
    expect(view.querySelector("[data-sample-card]")).toBeNull();
    expect(fixtures.loads).toEqual([]);
    act(() => setWebLocaleForTest("ko"));
    expect(view.querySelector("[data-feature-host-too-old]")?.textContent).toContain(t("featureSlots.hostTooOld.title", undefined, "ko"));
    expect(t("featureSlots.hostTooOld.title", undefined, "ko")).not.toBe(t("featureSlots.hostTooOld.title", undefined, "en"));
  });

  it("treats a host that names no contracts version as version 0", async () => {
    fixtures.push(status({ artifacts: true }));
    const view = await render("sample-card");
    await settle();
    expect(view.querySelector("[data-feature-host-too-old='goat.sample']")?.getAttribute("data-missing-capabilities")).toBe("");
    expect(fixtures.loads).toEqual([]);
  });

  it("loads and renders the feature once the host offers what it requires, and follows the host", async () => {
    fixtures.push(status({ artifacts: true, contractsVersion: 1 }));
    const view = await render("sample-card");
    await settle();
    expect(view.querySelector("[data-sample-card]")?.textContent).toBe("sample card row-1");
    expect(fixtures.loads).toEqual(["goat.sample"]);
    await act(async () => fixtures.push(status({ contractsVersion: 1 })));
    expect(view.querySelector("[data-feature-host-too-old='goat.sample']")).not.toBeNull();
  });

  it("remounts from the live status, never from one cached while no gated slot was mounted", async () => {
    fixtures.push(status({ artifacts: true, contractsVersion: 1 }));
    await render("sample-card");
    await settle();
    expect(sampleRenders.length).toBeGreaterThan(0);
    act(() => root?.unmount());
    container?.remove();
    // The host drops the capability while nothing gated is mounted.
    fixtures.push(status({ contractsVersion: 1 }));
    sampleRenders.length = 0;
    const view = await render("sample-card");
    await settle();
    expect(sampleRenders).toEqual([]);
    expect(view.querySelector("[data-feature-host-too-old='goat.sample']")?.getAttribute("data-missing-capabilities")).toBe("artifacts");
  });

  it("shows the host-too-old notice on a host that refuses subscribe_host_status", async () => {
    fixtures.push(null, "error");
    const view = await render("sample-card");
    await settle();
    expect(view.querySelector("[data-feature-host-too-old='goat.sample']")).not.toBeNull();
    expect(view.querySelector("[data-pending]")).toBeNull();
    expect(fixtures.loads).toEqual([]);
  });

  it("keeps a rendered feature mounted across a reconnect", async () => {
    fixtures.push(status({ artifacts: true, contractsVersion: 1 }));
    const view = await render("sample-card");
    await settle();
    const card = view.querySelector("[data-sample-card]");
    expect(card).not.toBeNull();
    await act(async () => fixtures.push(null, "reset"));
    expect(view.querySelector("[data-sample-card]")).toBe(card);
    expect(view.querySelector("[data-pending]")).toBeNull();
    await act(async () => fixtures.push(status({ artifacts: true, contractsVersion: 1 })));
    expect(view.querySelector("[data-sample-card]")).toBe(card);
  });
});

describe("host hello", () => {
  it("is the status's true flags and its contracts version, and nothing before a status", () => {
    expect(hostHelloOf(null)).toBeNull();
    const hello = hostHelloOf(status({ artifacts: true, forge: false, contractsVersion: 3 }));
    expect([...(hello?.capabilities ?? [])]).toEqual(["artifacts"]);
    expect(hello?.contractsVersion).toBe(3);
    expect(hostHelloOf(status({}))?.contractsVersion).toBe(0);
  });
});

describe("the app's registered features", () => {
  it("each provide a renderer for every slot they register in", async () => {
    const real = await vi.importActual<typeof import("./featureIndex.gen.ts")>("./featureIndex.gen.ts");
    expect(real.FEATURE_MANIFESTS.map((m) => m.id)).toEqual(["goat.bot-inspector", "goat.mcp-app", "goat.media-studio"]);
    for (const manifest of real.FEATURE_MANIFESTS) {
      const loaded = await manifest.load();
      for (const registration of manifest.slots) {
        expect(typeof loaded.default.slots[registration.slot as keyof WebFeatureModule["slots"]], manifest.id + " " + registration.slot).toBe("function");
      }
    }
  }, 60_000);
});
