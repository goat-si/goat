import "../app.css";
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

it("requires a second click to cancel and hides cancellation without permission", async () => {
  const load = async () => ({ runs: [{ id: 3, name: "Pending CI", runNumber: 13, attempt: 1, status: "queued", conclusion: null, event: "push", startedAt: null, updatedAt: null, url: null }], jobs: [], truncated: false });
  const cancel = vi.fn(async () => true);
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<WorkflowRuns load={load} />);
  await page.getByText("Workflow runs", { exact: true }).click();
  await expect.element(page.getByText(/Pending CI/)).toBeVisible();
  expect(document.body.textContent).not.toContain("Cancel run");
  root.render(<WorkflowRuns load={load} cancel={cancel} />);
  await page.getByRole("button", { name: "Cancel run" }).click();
  expect(cancel).not.toHaveBeenCalled();
  await page.getByRole("button", { name: "Confirm cancellation" }).click();
  expect(cancel).toHaveBeenCalledOnce();
  expect(cancel).toHaveBeenCalledWith(3);
  await expect.element(page.getByText("Cancellation requested")).toBeVisible();
});

it("does not offer cancellation for completed runs and disables it while an action is pending", async () => {
  const load = async () => ({ runs: [
    { id: 4, name: "Finished CI", runNumber: 14, attempt: 1, status: "completed", conclusion: "success", event: "push", startedAt: null, updatedAt: null, url: null },
    { id: 5, name: "Active CI", runNumber: 15, attempt: 1, status: "in_progress", conclusion: null, event: "push", startedAt: null, updatedAt: null, url: null },
  ], jobs: [], truncated: false });
  const cancel = vi.fn(async () => true);
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<WorkflowRuns load={load} cancel={cancel} disabled />);
  await page.getByText("Workflow runs", { exact: true }).click();
  await expect.element(page.getByText(/Finished CI/)).toBeVisible();
  const buttons = page.getByRole("button", { name: "Cancel run" });
  await expect.element(buttons).toBeDisabled();
  expect(document.querySelectorAll("button")).toHaveLength(1);
  expect(cancel).not.toHaveBeenCalled();
});

it("explains why unsupported workflow events cannot be cancelled", async () => {
  const load = async () => ({ runs: [{ id: 9, name: "Scheduled CI", runNumber: 9, attempt: 1, status: "queued", conclusion: null, event: "schedule", startedAt: null, updatedAt: null, url: null }], jobs: [], truncated: false });
  const cancel = vi.fn(async () => true);
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<WorkflowRuns load={load} cancel={cancel} />);
  await page.getByText("Workflow runs", { exact: true }).click();
  await expect.element(page.getByText("Cancellation is unavailable for this event.")).toBeVisible();
  expect(document.body.textContent).not.toContain("Cancel run");
  expect(cancel).not.toHaveBeenCalled();
});

it.each(["pull_request", "pull_request_target"])("allows cancellation for %s", async (event) => {
  const load = async () => ({ runs: [{ id: 10, name: "PR CI", runNumber: 10, attempt: 1, status: "in_progress", conclusion: null, event, startedAt: null, updatedAt: null, url: null }], jobs: [], truncated: false });
  const cancel = vi.fn(async () => true);
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<WorkflowRuns load={load} cancel={cancel} />);
  await page.getByText("Workflow runs", { exact: true }).click();
  await page.getByRole("button", { name: "Cancel run" }).click();
  await page.getByRole("button", { name: "Confirm cancellation" }).click();
  expect(cancel).toHaveBeenCalledWith(10);
});

it("renders typed dispatch inputs and confirms before starting the workflow", async () => {
  const load = async () => ({ runs: [], jobs: [], truncated: false, workflows: [{ id: 42, name: "Deploy", inputs: [{ name: "target", description: "Destination", type: "choice", required: true, options: ["staging", "production"] }, { name: "dry_run", description: "Dry run", type: "boolean", required: false, defaultValue: "false" }] }] });
  const dispatch = vi.fn(async () => true);
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<WorkflowRuns load={load as unknown as import("react").ComponentProps<typeof WorkflowRuns>["load"]} dispatch={dispatch} />);
  await page.getByText("Workflow runs", { exact: true }).click();
  await page.getByRole("button", { name: "Run workflow" }).click();
  await page.getByLabelText("Workflow").selectOptions("42");
  await page.getByLabelText("Destination").selectOptions("production");
  await page.getByRole("button", { name: "Run workflow" }).click();
  expect(dispatch).not.toHaveBeenCalled();
  await page.getByRole("button", { name: "Confirm workflow run" }).click();
  expect(dispatch).toHaveBeenCalledWith(42, { target: "production", dry_run: "false" });
});

it("submits string, numeric and environment inputs", async () => {
  const load = async () => ({ runs: [], jobs: [], truncated: false, workflows: [{ id: 43, name: "Release", inputs: [{ name: "note", description: "Note", type: "string", required: true }, { name: "count", description: "Count", type: "number", required: true }, { name: "environment", description: "Environment", type: "environment", required: true }] }] });
  const dispatch = vi.fn(async () => true);
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<WorkflowRuns load={load as unknown as import("react").ComponentProps<typeof WorkflowRuns>["load"]} dispatch={dispatch} />);
  await page.getByText("Workflow runs", { exact: true }).click();
  await page.getByRole("button", { name: "Run workflow" }).click();
  await page.getByLabelText("Workflow").selectOptions("43");
  await page.getByLabelText("Note").fill("Release notes");
  await page.getByLabelText("Count").fill("3");
  await page.getByLabelText("Environment").fill("production");
  await page.getByRole("button", { name: "Run workflow" }).click();
  await page.getByRole("button", { name: "Confirm workflow run" }).click();
  expect(dispatch).toHaveBeenCalledWith(43, { note: "Release notes", count: "3", environment: "production" });
});

it("explains when some workflow definitions were omitted", async () => {
  const load = async () => ({ runs: [], jobs: [], truncated: false });
  const loadWorkflows = async () => ({ workflows: [{ id: 44, name: "Valid", inputs: [] }], truncated: true });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<WorkflowRuns load={load} loadWorkflows={loadWorkflows} dispatch={async () => true} />);
  await page.getByText("Workflow runs", { exact: true }).click();
  await page.getByRole("button", { name: "Run workflow" }).click();
  await expect.element(page.getByText("Some workflows were omitted.")).toBeVisible();
  await page.getByLabelText("Workflow").selectOptions("44");
  await expect.element(page.getByRole("button", { name: "Run workflow" })).toBeEnabled();
});
