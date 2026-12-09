// Lane goat2_pr_presentation_parity S3: bot home task rows show their pull requests as GOAT 1's work rows do
// (v1 GoatBotHomeWork.tsx:574 + GoatBotPullRequestChips.tsx @916b5ccc1b2), from the host's ThreadCard.pullRequests.
import { createRoot } from "react-dom/client";
import { act } from "react";
import { expect, it } from "vitest";
import { page } from "vitest/browser";
import type { ThreadCard } from "../../../../host/wire.ts";
import { BotOverviewTasks } from "../../../../bot-home/BotOverviewTasks.tsx";
import "../../../../app.css";

const at = "2026-12-05T02:00:00Z";
function task(id: string, title: string, pullRequests?: Array<{ repository: string; number: number; state: string }>): ThreadCard {
  return {
    id, kind: "worker", title, projectId: null, botId: "main", parent: { threadId: "t-bot", byItemId: "i-" + id },
    engine: { providerInstanceId: "codex", modelSelection: { instanceId: "codex", model: "m" }, runtimeMode: "full-access", cwd: "/repo" },
    engineRef: null, status: "idle", needsYou: null, latestAnswerExcerpt: "done", children: { running: 0, total: 0 }, followUpMode: "steer",
    archivedAt: null, updatedAt: at, epoch: "e", appliedSeq: 1, cardSeq: 1,
    ...(pullRequests ? { pullRequests: pullRequests.map((pr) => ({ host: "github.com", url: "https://github.com/" + pr.repository + "/pull/" + pr.number, title: "t", headBranch: "h", baseBranch: "b", isDraft: false, ...pr })) } : {}),
  } as unknown as ThreadCard;
}

it("shows each task's pull requests inline on a single compact subline with overflow +N count", async () => {
  await page.viewport(900, 600);
  const host = document.createElement("div"); host.style.cssText = "width:320px;padding:12px"; document.body.append(host);
  const root = createRoot(host);
  const tasks = [
    task("a", "Ship the sidebar badge", [{ repository: "goat-si/goat", number: 41, state: "open" }]),
    task("b", "Land three slices", [{ repository: "goat-si/goat", number: 42, state: "merged" }, { repository: "goat-si/goat", number: 43, state: "closed" }, { repository: "goat-si/goat", number: 44, state: "open" }]),
    task("c", "Two repositories", [{ repository: "goat-si/goat", number: 45, state: "open" }, { repository: "lidge-ai/ima2-gen", number: 7, state: "reopening" }]),
    task("d", "No pull request"),
  ];
  try {
    act(() => root.render(<BotOverviewTasks tasks={tasks} now={new Date("2026-12-05T02:05:00Z")} onOpenTask={() => {}} />));
    const row = (id: string) => host.querySelector<HTMLElement>('[data-task="' + id + '"]')!;
    await expect.poll(() => row("a")?.textContent ?? "").toContain("#41");
    // Default done cutoff is 2 rows; expand to inspect rows c and d as well.
    expect(host.querySelectorAll("button[data-task]")).toHaveLength(2);
    act(() => host.querySelector<HTMLButtonElement>("button[data-tasks-done-toggle]")!.click());
    expect(host.querySelectorAll("button[data-task]")).toHaveLength(4);

    expect(row("a").textContent).toContain("#41Open");
    expect(row("a").textContent).toContain("Pull request goat-si/goat#41, open");
    // Compact single-line mode: at most one inline PR chip plus +N overflow so the task row stays <= 2 lines.
    expect(row("b").textContent).toContain("#42");
    expect(row("b").textContent).toContain("Pull request goat-si/goat#42, merged");
    expect(row("b").textContent).not.toContain("#43");
    expect(row("b").textContent).not.toContain("#44");
    expect(row("b").textContent).toContain("+2");
    expect(row("b").querySelector("[data-task-subline]")!.getBoundingClientRect().height).toBeLessThanOrEqual(24);
    // Spanning repositories names the visible repository and keeps full spoken metadata in aria-label.
    expect(row("c").textContent).toContain("goat#45");
    expect(row("c").textContent).toContain("+1");
    expect(row("d").querySelector("[data-task-pull-requests]")).toBeNull();
    // The row control's spoken name carries the chips (its explicit aria-label would otherwise hide them).
    expect(row("a").getAttribute("aria-label")).toBe("Ship the sidebar badge, Done, Pull request goat-si/goat#41, open");
    expect(row("b").getAttribute("aria-label")).toContain("Pull request goat-si/goat#42, merged, Pull request goat-si/goat#43, closed, 1 more pull request");
    expect(row("d").getAttribute("aria-label")).toBe("No pull request, Done");
    // The chips sit inline inside the row button: no block element inside it.
    expect(row("b").querySelector("[data-task-pull-requests]")!.tagName).toBe("SPAN");
    expect(row("b").querySelector("div")).toBeNull();
    // State tones resolve to different colours on screen (open vs merged).
    const colour = (id: string, n: number) => getComputedStyle(row(id).querySelectorAll<HTMLElement>("[data-task-pull-requests] span.inline-flex")[n]!).color;
    expect(new Set([colour("a", 0), colour("b", 0)]).size).toBe(2);
    await page.screenshot({ element: host, path: "../../../../../../.vitest/pr-presentation-bot-tasks.png" });
  } finally { act(() => root.unmount()); host.remove(); }
});
