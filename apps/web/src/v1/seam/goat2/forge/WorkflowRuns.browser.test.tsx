import "../../../../app.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { WorkflowRuns } from "./WorkflowRuns.tsx";

let root: ReturnType<typeof createRoot> | undefined;
let container: HTMLDivElement | undefined;
afterEach(() => { root?.unmount(); container?.remove(); });
it("loads runs and then jobs only when opened", async () => {
  const load = vi.fn(async (runId?: number) => runId === undefined
    ? { runs: [{ id: 1, name: "CI", runNumber: 12, attempt: 2, status: "completed", conclusion: "success", event: "push", startedAt: null, updatedAt: null, url: "https://github.com/owner/repo/actions/runs/1" }], jobs: [], truncated: true }
    : { runs: [], truncated: true, jobs: [{ id: 2, name: "build", status: "completed", conclusion: "success", startedAt: "2026-01-01T00:00:00Z", completedAt: "2026-01-01T00:00:10Z" }] });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<WorkflowRuns load={load} />);
  await page.getByText("Workflow runs", { exact: true }).click();
  await expect.element(page.getByText(/CI #12/)).toBeVisible();
  await expect.element(page.getByText("Showing the latest 30 runs")).toBeVisible();
  expect(load).toHaveBeenCalledTimes(1);
  await page.getByText(/CI #12/).click();
  await expect.element(page.getByText(/build · completed \/ success · 10s/)).toBeVisible();
  await expect.element(page.getByText("Showing the first 50 jobs")).toBeVisible();
  expect(load).toHaveBeenLastCalledWith(1);
});
