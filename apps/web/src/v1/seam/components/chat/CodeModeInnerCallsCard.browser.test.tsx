// Chromium render of Universal Code Mode inner calls inside the real V1ThreadTimeline, light and dark.
// Captures the three states reviewers check (collapsed summary row, expanded flat sub-rows, one sub-row's detail)
// into .vitest/code-mode-bc/ and checks the collapsed summary stays on one line without overflow.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { ThreadCard } from "@goat2/contracts-rs";
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { V1I18n } from "../../goat2/i18n.tsx";
import { V1ThreadTimeline } from "../../goat2/timeline/V1ThreadTimeline.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-09T03:00:00Z";
const CELL_CODE = [
  'const pr = await goat.call("pull_request.link", { url: "https://github.com/goat-si/goat/pull/4848" });',
  'await goat.call("pull_request.watch", { number: 4848, repo: "goat-si/goat" });',
  "return pr;",
].join("\n");

function fixtureLines(threadId: string) {
  const many = Array.from({ length: 10 }, (_, index) => ({
    path: index % 3 === 0 ? "thread.read" : index % 3 === 1 ? "memory.search" : "task.create",
    status: index === 4 ? "failed" : "completed",
    durationMs: 40 + index * 37,
    ...(index === 4 ? { errorCode: "permission_denied", argsSummary: '{"title":"Ship fix"}' } : {}),
    ...(index % 3 === 0 ? { argsSummary: `{"threadId":"thr_${index}c33188d9bc5409fb3b3773178b7e838"}`, summary: `thread thr_${index}c33188d9bc5409fb3b3773178b7e838` } : {}),
    ...(index % 3 === 1 ? { argsSummary: '{"query":"code mode inner calls"}', summary: "4 results" } : {}),
  }));
  return [
    makeLine(1, AT, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
    makeLine(2, AT, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem(threadId, "r", "cell-pr", AT, {
      type: "dynamic_tool", toolName: "mcp__goat__goat_run", input: { code: CELL_CODE },
      outputMeta: { innerCalls: [
        { path: "pull_request.link", status: "completed", durationMs: 859, argsSummary: '{"url":"https://github.com/goat-si/goat/pull/4848"}', summary: "thread thr_2c33188d9bc5409fb3b3773178b7e838" },
        { path: "pull_request.watch", status: "completed", durationMs: 7900, argsSummary: '{"number":4848,"repo":"goat-si/goat"}', summary: "watching" },
      ] },
    }) }),
    makeLine(3, AT, { type: "item.completed", runId: "r", engineLocator: null, item: makeItem(threadId, "r", "cell-many", AT, {
      type: "dynamic_tool", toolName: "mcp__goat__goat_run", input: { code: "for (const id of ids) await goat.call(\"thread.read\", { threadId: id });" },
      outputMeta: { innerCalls: many, innerCallsTotal: 17 },
    }) }),
    makeLine(4, AT, { type: "run.finished", runId: "r", outcome: "completed" }),
  ];
}

let root: Root | null = null;
let host: HTMLDivElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = null;
  host = null;
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
});

for (const theme of ["light", "dark"] as const) {
  it(`renders Code Mode inner calls in the timeline (${theme})`, async () => {
    await page.viewport(900, 900);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.setAttribute("data-theme", theme);
    const world = demoWorld();
    const base = Object.values(world.threads)[0]!.card;
    const card: ThreadCard = { ...base, id: "t-code-mode-bc", kind: "user" };
    const lines = fixtureLines(card.id);
    world.threads[card.id] = { card, lines };
    const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
    await vi.waitFor(() => expect(client.getSnapshot().connection).toBe("open"));
    const stop = client.watchThread(card.id);
    await vi.waitFor(() => expect(client.getSnapshot().state.threads[card.id]?.caughtUp).toBe(true));
    host = document.createElement("div");
    host.setAttribute("data-v1", "");
    host.className = "bg-background p-4 text-foreground";
    host.style.cssText = "width:720px;height:480px;display:flex;flex-direction:column";
    document.body.append(host);
    root = createRoot(host);
    await act(async () => {
      root!.render(createElement(HostProvider, { value: { client, now: () => new Date(AT), desktop: false, build: null }, children: createElement(V1I18n, { children: createElement(V1ThreadTimeline, { threadId: card.id, lines, streaming: {}, onOpenThread: vi.fn() }) }) }));
    });
    // The finished run folds its work under "Worked for ..." and groups the two cells; open both folds the way a
    // person would before looking at the cells.
    for (let fold = 0; fold < 4 && host.querySelectorAll("[data-code-mode-inner-calls]").length < 2; fold += 1) {
      await vi.waitFor(() => expect(host!.querySelector('[aria-expanded="false"]')).not.toBeNull());
      await act(async () => host!.querySelector<HTMLElement>('[aria-expanded="false"]')!.click());
    }
    await vi.waitFor(() => expect(host!.querySelectorAll("[data-code-mode-inner-calls]")).toHaveLength(2));
    // Keep the outer "Ran code mode" rows closed so the captures show the inner calls as a reader first meets them.
    for (const open of host.querySelectorAll<HTMLElement>('[data-v2-item-type="dynamic_tool"] [aria-expanded="true"], [data-v2-item-type="dynamic_tool"][aria-expanded="true"]')) {
      if (open.closest("[data-code-mode-inner-calls]") === null) await act(async () => open.click());
    }
    const shot = (state: string) => page.screenshot({ element: host!, path: `../../../../../../../.vitest/code-mode-bc/${theme}-${state}.png` });

    await shot("1-default");
    const assertOneLine = () => {
      for (const summary of host!.querySelectorAll<HTMLButtonElement>("[data-code-mode-inner-calls-toggle]")) {
        expect(summary.getAttribute("aria-expanded")).toBe("false");
        expect(summary.getBoundingClientRect().height).toBeLessThanOrEqual(24);
        expect(summary.scrollWidth).toBeLessThanOrEqual(summary.clientWidth);
      }
    };
    assertOneLine();
    // Narrow well: the chips truncate instead of wrapping or pushing the status and time out of the row.
    host.style.width = "320px";
    await vi.waitFor(() => expect(host!.getBoundingClientRect().width).toBe(320));
    assertOneLine();
    host.style.width = "720px";
    const [prCell] = host.querySelectorAll<HTMLElement>("[data-code-mode-inner-calls]");
    const toggle = prCell!.querySelector<HTMLButtonElement>("[data-code-mode-inner-calls-toggle]")!;
    if (toggle.getAttribute("aria-expanded") === "false") await act(async () => toggle.click());
    await shot("2-expanded");
    const firstCall = prCell!.querySelector<HTMLButtonElement>("[data-code-mode-inner-call-toggle]")!;
    await act(async () => firstCall.click());
    await shot("3-detail");
    stop();
  });
}

