import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { blankCard, FakeHost, item, line } from "../host/fakeHost.ts";
import { demoTurnCheckpoints } from "../host/fake-host/helpers.ts";
import { memoryStorage } from "../host/outbox.ts";
import { V1I18n } from "../i18n.tsx";
import { V1ThreadTimeline } from "./V1ThreadTimeline.tsx";

const at = "2026-12-14T09:11:00.000Z";

it.each(["light", "dark"])("shows the tool audit and confirms a workspace-only revert in %s", async (theme) => {
  const world = demoWorld();
  const threadId = "repo-check-" + theme;
  const card = blankCard(threadId, "user", "Review the export", at, { model: "antigravity", cwd: "/repo", botId: null, parent: null });
  const lines = [
    line(1, at, { type: "thread.created", kind: card.kind, title: card.title, projectId: null, botId: null, parent: null, engine: card.engine, followUpMode: card.followUpMode }),
    line(2, at, { type: "input.accepted", inputId: "u1", from: { kind: "user" }, mode: "followup", text: "Check the CSV export for missing column names.", clientRequestId: "check" } as Parameters<typeof line>[2]),
    line(3, at, { type: "run.started", runId: "r1", inputIds: ["u1"], generation: 1, engineRef: null }),
    line(4, at, { type: "item.completed", runId: "r1", engineLocator: null, item: item(threadId, "r1", "read", at, {
      type: "dynamic_tool", toolName: "Read", title: "Read export.ts", input: { file_path: "src/export.ts" },
      nativeItemRef: { driver: "antigravity", nativeId: "read", strength: "weak", autoReview: "approved" },
    }) }),
    line(5, at, { type: "item.completed", runId: "r1", engineLocator: null, item: item(threadId, "r1", "a1", at, {
      type: "assistant_message", messageId: "a1", streaming: false, text: "The first row uses the field names from the schema. Empty names are currently allowed.",
    }) }),
    line(6, at, { type: "run.finished", runId: "r1", outcome: "completed" }),
    line(7, at, { type: "input.accepted", inputId: "u2", from: { kind: "user" }, mode: "followup", text: "Use the field ID when a name is missing.", clientRequestId: "fix" } as Parameters<typeof line>[2]),
    line(8, at, { type: "run.started", runId: "r2", inputIds: ["u2"], generation: 1, engineRef: null }),
    line(9, at, { type: "item.completed", runId: "r2", engineLocator: null, item: item(threadId, "r2", "a2", at, {
      type: "assistant_message", messageId: "a2", streaming: false, text: "Updated the header row and added a test for an empty field name.",
    }) }),
    line(10, at, { type: "run.finished", runId: "r2", outcome: "completed" }),
  ];
  world.threads[threadId] = { card: { ...card, appliedSeq: lines.length }, lines };
  const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
  vi.spyOn(client, "vcsDiff").mockResolvedValue(demoTurnCheckpoints(lines, undefined));
  const command = vi.spyOn(client, "command");
  const setDraft = vi.fn();
  const host = document.createElement("div");
  host.className = "flex h-screen w-full bg-background text-foreground";
  host.setAttribute("data-v1", "");
  host.style.cssText = "display:flex;flex-direction:column;width:100vw;height:100vh;background:var(--background);";
  const html = document.documentElement;
  const wasDark = html.classList.contains("dark");
  html.classList.toggle("dark", theme === "dark");
  await page.viewport(880, 620);
  document.body.append(host);
  const root = createRoot(host);
  try {
    root.render(<HostProvider value={{ client, now: () => new Date(at), desktop: false, build: null }}>
      <V1I18n><V1ThreadTimeline threadId={threadId} lines={lines} streaming={{}} cwd="/repo" onOpenThread={vi.fn()} onSetComposerDraft={setDraft} /></V1I18n>
    </HostProvider>);
    const buttons = () => host.querySelectorAll<HTMLButtonElement>('button[aria-label="Edit from here"]:not([aria-disabled])');
    await vi.waitFor(() => expect(buttons()).toHaveLength(2), { timeout: 8000 });
    await page.getByText(/Worked for/).click();
    await vi.waitFor(() => expect(host.querySelector("[data-auto-review]")?.textContent).toBe("Auto-approved"));
    await document.fonts.ready;
    await Promise.all(host.getAnimations({ subtree: true }).filter((a) =>
      Number.isFinite(a.effect?.getComputedTiming().endTime),
    ).map((a) => a.finished.catch(() => a.playState)));
    const edit = buttons()[1]!;
    edit.focus();
    await userEvent.keyboard("{Enter}");
    await vi.waitFor(() => expect(document.querySelector("[data-edit-from-here-menu]")).not.toBeNull());
    const badge = host.querySelector<HTMLElement>("[data-auto-review]")!;
    const bounds = badge.getBoundingClientRect();
    expect(document.elementFromPoint(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2)?.closest("[data-auto-review]")).toBe(badge);
    await page.screenshot({ path: "../../.vitest/lane-e-" + theme + ".png" });
    const revert = document.querySelector<HTMLButtonElement>('[data-edit-from-here-option="revert"]');
    expect(revert?.textContent).toContain("Revert to here");
    await expect.element(page.getByText("Auto-approved")).toBeVisible();
    await userEvent.click(revert!);
    const confirm = () => document.querySelector<HTMLButtonElement>("[data-checkpoint-confirm-restore]");
    await vi.waitFor(() => expect(confirm()?.disabled).toBe(false));
    expect(document.querySelector("[data-checkpoint-copy-only]")).toBeNull();
    expect(command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "revert_checkpoint" }));
    await userEvent.click(page.getByRole("button", { name: "Cancel", exact: true }));
    await vi.waitFor(() => expect(confirm()).toBeNull());
    expect(command).not.toHaveBeenCalledWith(expect.objectContaining({ type: "revert_checkpoint" }));
    edit.focus();
    await userEvent.keyboard("{Enter}");
    await page.getByText("Revert to here", { exact: true }).click();
    await vi.waitFor(() => expect(confirm()?.disabled).toBe(false));
    await userEvent.click(confirm()!);
    await vi.waitFor(() => expect(command).toHaveBeenCalledWith(expect.objectContaining({ type: "revert_checkpoint", threadId, turn: 1, restoreFiles: true })));
    await vi.waitFor(() => expect(host.querySelector("[data-checkpoint-undo-action]")).not.toBeNull());
    expect(setDraft).not.toHaveBeenCalled();
  } finally {
    root.unmount();
    client.close();
    host.remove();
    html.classList.toggle("dark", wasDark);
  }
}, 30_000);
