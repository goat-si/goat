import { act } from "react";
import { createRoot } from "react-dom/client";
import { page } from "vitest/browser";
import { expect, it } from "vitest";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { getWebLocale, loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { HostClient } from "../host/client.ts";
import { FakeHost, blankCard } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { InboxScreen } from "./InboxScreen.tsx";
import { installGoat2InboxPort, setGoat2InboxSource, type Goat2InboxResolve } from "./source.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const FIXED_NOW = () => new Date("2026-12-06T01:15:00Z");

it("renders loaded and outdated remote requests at narrow and wide widths in both themes", async () => {
  const wasDark = document.documentElement.classList.contains("dark");
  const colorScheme = document.documentElement.style.colorScheme;
  const machine = { nodeId: "peer", name: "Studio" };
  const base = blankCard("ready", "thread", "Ready request", "2026-12-05T00:00:00Z", { botId: null, parent: null, model: "m", cwd: "/tmp" });
  const ready = { ...base, machine, status: "needs_you" as const, openAsks: 1 };
  const old = { ...ready, machine: { nodeId: "old-peer", name: "Laptop" }, id: "old", title: "Older peer", needsYou: { kind: "approval" as const, summary: "Approve deployment" } };
  const key = threadKey(ready.id, machine), oldKey = threadKey(old.id, old.machine);
  setGoat2InboxSource({ connected: true, waiting: [key], unwatched: [oldKey], outdated: [oldKey], cards: { [key]: ready, [oldKey]: old }, threads: { [key]: { caughtUp: true, items: {}, open: [{ type: "request.opened", requestId: "req", runId: "r", itemId: null, kind: "approval", summary: "Approve release", at: base.updatedAt } as never] } } });
  const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
  client.decisionFreeText = () => true;
  const host = document.createElement("div"); host.setAttribute("data-v1", ""); host.style.height = "800px"; document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(<HostProvider value={{ client, desktop: false, build: null, now: FIXED_NOW }}><InboxScreen onOpenThread={() => {}} /></HostProvider>));
    for (const theme of ["light", "dark"]) for (const width of [360, 1100]) {
      await page.viewport(width, 800);
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;
      host.style.width = `${width}px`;
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      const loaded = host.querySelector("[data-inbox-item]");
      const outdated = host.querySelector("[data-inbox-card]");
      expect(loaded?.textContent).toContain("On Studio");
      expect(outdated?.textContent).toContain("Update GOAT 2 on Laptop");
      expect(outdated?.querySelector("button")).toBeNull();
      expect(host.scrollWidth).toBeLessThanOrEqual(width);
    }
  } finally {
    await act(async () => root.unmount()); host.remove(); client.close(); setGoat2InboxSource(null);
    document.documentElement.classList.toggle("dark", wasDark);
    document.documentElement.style.colorScheme = colorScheme;
  }
});

it("fits localized filters, clears a miss, and resolves a pending decision to an empty inbox", async () => {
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

    const pane = host.querySelector<HTMLElement>(".goat2-inbox-split-sidebar")!;
    const rail = host.querySelector<HTMLElement>("[data-inbox-sidebar]")!;
    await act(async () => rail.querySelector<HTMLButtonElement>("[data-inbox-filter='questions']")!.click());
    try {
      for (const locale of ["en", "ko", "ja", "zh", "de", "es", "fr", "pt-BR", "ru"] as const) {
        await act(async () => {
          await loadWebLocale(locale);
          setWebLocaleForTest(locale);
        });
        expect(getWebLocale()).toBe(locale);
        for (const width of [168, 236, 260, 300]) {
          pane.style.width = `${width}px`;
          const buttons = [...rail.querySelectorAll<HTMLElement>("[data-inbox-filter]")];
          expect(buttons).toHaveLength(4);
          const title = rail.querySelector<HTMLElement>(".goat2-inbox-list-scroll p")!;
          expect(title.offsetHeight).toBeLessThanOrEqual(Math.ceil(parseFloat(getComputedStyle(title).lineHeight)));
          const tops = buttons.map((button) => button.getBoundingClientRect().top);
          if (locale === "en" && width >= 260) expect(tops[0]).toBe(tops[3]);
          expect(tops[0]).toBe(tops[1]);
          expect(tops[2]).toBe(tops[3]);
          for (const button of buttons) expect(button.scrollWidth).toBeLessThanOrEqual(button.clientWidth);
          // Exercise wider system font metrics even on hosts with narrow default glyphs.
          if (locale === "es" && width === 168) {
            await page.screenshot({ element: pane, path: "../../../../.vitest/inbox-es-narrow.png" });
            for (const button of buttons) button.style.letterSpacing = "0.08em";
            expect(rail.scrollWidth).toBeLessThanOrEqual(rail.clientWidth);
            for (const button of buttons) {
              expect(button.scrollWidth).toBeLessThanOrEqual(button.clientWidth);
              button.style.removeProperty("letter-spacing");
            }
          }
          expect(rail.scrollWidth, `${locale} at ${width}`).toBeLessThanOrEqual(rail.clientWidth);
        }
      }
    } finally {
      pane.style.removeProperty("width");
      await act(async () => setWebLocaleForTest(null));
    }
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
