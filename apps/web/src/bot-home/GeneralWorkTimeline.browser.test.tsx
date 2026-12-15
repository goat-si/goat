import { act } from "react";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { item, line } from "../host/fakeHost.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { connectedClient, makeBotCard, mountWithHost, threadSubId } from "./botChatTestHarness.tsx";
import { WorkerPanel } from "./WorkerPanel.tsx";

for (const theme of ["light", "dark"]) {
  it(`keeps commands inside the general task drawer in ${theme} mode`, async () => {
    await page.viewport(760, 720);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    setWebLocaleForTest("en");
    const threadId = "research";
    const runId = "run";
    const card = makeBotCard(threadId, {
      kind: "worker", botWorkKind: "general", title: "Prepare a travel guide for Kyoto",
      status: "running", activeRunId: runId, activeRunStartedAt: "2026-11-30T00:00:00Z",
    });
    const { transport, client } = connectedClient(card);
    const open = vi.fn();
    const mounted = mountWithHost(client, <WorkerPanel threadId={threadId} onBack={vi.fn()} onOpen={open} />);
    const { host } = mounted;
    host.style.cssText = "height:42rem; width:28rem; --goat2-bot-panel-width:100%; background:var(--goat2-surface);color:var(--goat2-ink)";
    try {
      const subId = threadSubId(transport);
      act(() => {
        transport.emit({ type: "thread_event", subId, threadId, line: line(1, card.activeRunStartedAt!, { type: "run.started", runId, inputIds: [], generation: 1, engineRef: null }) });
        ["rg Kyoto guide", "cat sights.txt", "aside exec 'Kyoto transport'", "pandoc guide.md -o Kyoto.pdf"].forEach((input, idx) => {
          const at = `2026-11-30T00:00:${idx + 10}Z`;
          const tool = item(threadId, runId, "c" + idx, at, { type: "command_execution", input, exitCode: 0 });
          transport.emit({ type: "thread_event", subId, threadId, line: line(idx + 2, at, { type: "item.completed", runId, engineLocator: null, item: tool }) });
        });
        transport.emit({ type: "thread_caught_up", subId, threadId, cursor: { epoch: "e1", seq: 5 } });
      });
      await vi.waitFor(() => expect(host.textContent).toMatch(/document/i));
      await page.screenshot({ element: host, path: `../../../../.vitest/general-after-${theme}.png` });
      expect(host.textContent).not.toContain("pandoc");
      const step = host.querySelector<HTMLButtonElement>('[data-general-step="research"]')!;
      expect(step.textContent).toContain("3");
      act(() => step.click());
      expect(document.querySelector("dialog[open]")?.textContent).toContain("cat sights.txt");
      act(() => document.querySelector<HTMLButtonElement>("dialog button")!.click());
      expect(document.querySelector("dialog[open]")).toBeNull();
      host.style.width = "18rem";
      expect(host.scrollWidth).toBe(host.clientWidth);
      act(() => host.querySelector<HTMLButtonElement>("[data-worker-open-in-threads]")!.click());
      expect(open).toHaveBeenCalledOnce();
    } finally {
      mounted.unmount();
      client.close();
      setWebLocaleForTest(null);
      document.documentElement.classList.remove("dark");
      document.documentElement.style.colorScheme = "";
    }
  });
}


it.each(["A three-day itinerary", "**완료** [PR](url) " + "x".repeat(2000)])(
  "opens the full result below a bounded preview and dismisses it with Escape (case %$)", async (text) => {
  setWebLocaleForTest("en");
  const threadId = "guide";
  const runId = "run";
  const at = "2026-11-30T00:00:45Z";
  const { transport, client } = connectedClient(makeBotCard(threadId, {
    kind: "worker", botWorkKind: "general", title: "Kyoto travel guide", status: "idle",
    latestRunOutcome: "completed", latestRunCompletedAt: at,
  }));
  const mounted = mountWithHost(client, <WorkerPanel threadId={threadId} onBack={vi.fn()} onOpen={vi.fn()} />);
  try {
    const subId = threadSubId(transport);
    const answer = item(threadId, runId, "guide", at, { type: "assistant_message", messageId: "m",
      text, attachments: [{ name: "Kyoto.pdf", type: "file", id: "doc", mimeType: "application/pdf", sizeBytes: 130 }], streaming: false });
    act(() => {
      for (const event of [
        line(1, "2026-11-30T00:00:00Z", { type: "run.started", runId, inputIds: [], generation: 1, engineRef: null }),
        line(2, at, { type: "item.completed", runId, engineLocator: null, item: answer }),
        line(3, at, { type: "run.finished", runId, outcome: "completed" }),
      ]) transport.emit({ type: "thread_event", subId, threadId, line: event });
      transport.emit({ type: "thread_caught_up", subId, threadId, cursor: { epoch: "e1", seq: 3 } });
    });
    const card = page.getByRole("button", { name: /Kyoto.pdf/ });
    if (text.startsWith("**")) {
      await expect.element(card).toHaveAccessibleName(/^Kyoto\.pdf 완료 PR x{1,512}$/);
    }
    await card.click();
    await expect.element(page.getByRole("dialog").getByText(text)).toBeVisible();
    await userEvent.keyboard("{Escape}");
    await expect.element(page.getByRole("dialog")).not.toBeInTheDocument();
    await expect.element(card).toHaveFocus();
  } finally {
    mounted.unmount();
    client.close();
    setWebLocaleForTest(null);
  }
});
