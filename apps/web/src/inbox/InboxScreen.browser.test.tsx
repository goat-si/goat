import { act } from "react";
import { createRoot } from "react-dom/client";
import { page } from "vitest/browser";
import { expect, it } from "vitest";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { HostClient } from "../host/client.ts";
import { FakeHost, blankCard } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { InboxScreen } from "./InboxScreen.tsx";
import { installGoat2InboxPort, setGoat2InboxSource, type Goat2InboxResolve } from "./source.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const FIXED_NOW = () => new Date("2026-12-06T01:15:00Z");

it("clears a filter miss and resolves a pending decision to an empty inbox", async () => {
  await page.viewport(1200, 800);
  const resolved: Goat2InboxResolve[] = [];
  const uninstall = installGoat2InboxPort({
    resolve: async (body) => {
      resolved.push(body);
      setGoat2InboxSource({
        connected: true,
        waiting: [],
        cards: {},
        threads: {},
        inbox: { loaded: true, items: [], unavailable: null },
      });
      return { ok: true };
    },
  });

  const decisionCard = blankCard("t-dec", "thread", "Grok Bot Archive Test", "2026-12-06T01:00:00Z", { botId: null, parent: null, model: "m", cwd: "/workspace/goat2" });
  const decisionOpen = {
    type: "request.opened" as const,
    requestId: "req-dec-browser",
    runId: "run-1",
    itemId: null,
    kind: "decision" as const,
    summary: "Choose GOAT 2 server archive policy",
    context: "Select how long archives stay on disk.",
    requiredProfile: "owner",
    recommended: "opt-a",
    options: [
      { id: "opt-a", label: "Option A", consequence: "Retain 30 days locally." },
      { id: "opt-b", label: "Option B", consequence: "Retain 90 days compressed." },
      { id: "opt-c", label: "Option C", consequence: "Retain latest 5 snapshots." },
      { id: "opt-d", label: "Option D", consequence: "Disable archives." },
    ],
    at: "2026-12-06T01:00:00Z",
  };
  const hostDecision = {
    id: "decision:t-dec:req-dec-browser",
    source: "decision" as const,
    kind: "decision" as const,
    counted: true,
    dock: { threadId: "t-dec", requestId: "req-dec-browser" },
    from: { threadId: "t-dec", threadTitle: "Grok Bot Archive Test" },
    title: decisionOpen.summary,
    context: decisionOpen.context,
    options: decisionOpen.options,
    recommended: "opt-a",
    expiresAt: null,
    status: "open" as const,
    answer: null,
    answeredBy: null,
    createdAt: "2026-12-06T01:00:00Z",
    updatedAt: "2026-12-06T01:00:00Z",
    humanRequired: true,
    routedTo: "person" as const,
  };

  setGoat2InboxSource({
    connected: true,
    waiting: ["t-dec"],
    cards: { "t-dec": { ...decisionCard, status: "needs_you", openAsks: 1 } },
    threads: { "t-dec": { open: [decisionOpen as never], items: {}, caughtUp: true } },
    inbox: { loaded: true, items: [hostDecision], unavailable: null },
  } as NonNullable<Parameters<typeof setGoat2InboxSource>[0]>);

  const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
  client.decisionFreeText = () => true;
  const host = document.createElement("div");
  host.setAttribute("data-v1", "");
  host.style.width = "1200px";
  host.style.height = "800px";
  document.body.append(host);
  const root = createRoot(host);

  try {
    await act(async () => root.render(<HostProvider value={{ client, desktop: false, build: null, now: FIXED_NOW }}><InboxScreen onOpenThread={() => {}} /></HostProvider>));
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

    const rail = host.querySelector<HTMLElement>("[data-inbox-sidebar]")!;
    await act(async () => rail.querySelector<HTMLButtonElement>("[data-inbox-filter='questions']")!.click());
    await act(async () => rail.querySelector<HTMLButtonElement>("[data-inbox-clear-filters]")!.click());

    const sidebarRow = host.querySelector("[data-inbox-item]") as HTMLButtonElement | null;
    expect(sidebarRow?.textContent).toContain("Grok Bot Archive Test");
    await act(async () => sidebarRow?.click());

    expect(host.querySelector("[data-inbox-required-profile='owner']")?.textContent).toContain("owner");
    const options = host.querySelectorAll("[data-inbox-option]");
    expect(options).toHaveLength(4);
    // Options sit inside the decision card without a border of their own: a recessed tonal fill (DESIGN.md NO 6).
    const restingOption = getComputedStyle(options[2] as HTMLElement);
    expect(restingOption.borderTopWidth).toBe("0px");
    expect(restingOption.backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
    expect(options[0]?.textContent).toContain("Recommended");
    expect(options[1]?.textContent).toContain("Retain 90 days compressed.");
    expect(host.querySelector("[data-inbox-free-text]")).not.toBeNull();

    await act(async () => (options[1] as HTMLButtonElement).click());
    const submitBtn = host.querySelector("[data-inbox-submit]") as HTMLButtonElement;
    expect(submitBtn.disabled).toBe(false);
    await act(async () => submitBtn.click());

    expect(resolved).toEqual([
      { threadId: "t-dec", requestId: "req-dec-browser", outcome: "decided", optionId: "opt-b" },
    ]);
    expect(host.querySelector("[data-inbox-empty]")?.textContent).toContain("All caught up");
  } finally {
    uninstall();
    await act(async () => root.unmount());
    host.remove();
    client.close();
    setGoat2InboxSource(null);
  }
});
