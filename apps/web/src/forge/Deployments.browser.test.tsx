import "../app.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { Deployments } from "./Deployments.tsx";

let root: ReturnType<typeof createRoot> | undefined;
let container: HTMLDivElement | undefined;
afterEach(() => { root?.unmount(); container?.remove(); });

it("retries a failed post-review refresh when reopened and can refresh loaded deployments", async () => {
  const before = { deployments: [], pendingReviews: [{ runId: 7, environments: [{ id: 4, name: "production" }], canApprove: true }], truncated: false };
  const after = { deployments: [{ id: 2, environment: "production", state: "success", environmentUrl: null }], pendingReviews: [], truncated: false };
  const load = vi.fn().mockResolvedValueOnce(before).mockRejectedValueOnce(new Error("offline")).mockResolvedValue(after);
  const review = vi.fn(async () => true);
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<Deployments load={load} review={review} />);
  await page.getByText("Deployments", { exact: true }).click();
  await page.getByRole("button", { name: "Approve" }).click();
  (page.getByRole("button", { name: "Confirm approval" }).element() as HTMLButtonElement).focus();
  await userEvent.keyboard("{Enter}");
  await expect.element(page.getByRole("alert")).toHaveTextContent("Could not load deployments.");
  await page.getByText("Deployments", { exact: true }).click();
  await page.getByText("Deployments", { exact: true }).click();
  await expect.element(page.getByText("production · Succeeded")).toBeVisible();
  expect(load).toHaveBeenCalledTimes(3);
  await page.getByRole("button", { name: "Refresh deployments" }).click();
  await expect.poll(() => load.mock.calls.length).toBe(4);
});

it("retries a failed deployment read without closing the panel", async () => {
  const load = vi.fn().mockRejectedValueOnce(new Error("offline")).mockResolvedValue({ deployments: [], pendingReviews: [], truncated: false });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<Deployments load={load} />);
  await page.getByText("Deployments", { exact: true }).click();
  await expect.element(page.getByRole("alert")).toHaveTextContent("Could not load deployments.");
  await page.getByRole("button", { name: "Retry deployments" }).click();
  await expect.element(page.getByText("No deployments or pending reviews.")).toBeVisible();
});

it("shows the head deployments and confirms a review with an optional comment", async () => {
  const review = vi.fn(async () => true);
  const load = async () => ({ deployments: [{ id: 1, environment: "production", state: "success", environmentUrl: "https://example.test/" }], pendingReviews: [{ runId: 7, environments: [{ id: 4, name: "production" }], canApprove: true }], truncated: false });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<Deployments load={load} review={review} />);
  await page.getByText("Deployments", { exact: true }).click();
  await expect.element(page.getByText("production · Succeeded")).toBeVisible();
  await page.getByRole("button", { name: "Approve" }).click();
  expect(review).not.toHaveBeenCalled();
  await page.getByRole("textbox", { name: "Comment (optional)" }).fill("ship it");
  (page.getByRole("button", { name: "Confirm approval" }).element() as HTMLButtonElement).focus();
  await userEvent.keyboard("{Enter}");
  expect(review).toHaveBeenCalledWith(7, [4], "approved", "ship it");
});

it("does not offer a review to a non-reviewer or link an insecure URL", async () => {
  const load = async () => ({ deployments: [{ id: 1, environment: "preview", state: null, environmentUrl: "http://example.test/" }], pendingReviews: [{ runId: 7, environments: [{ id: 4, name: "production" }], canApprove: false }], truncated: true });
  const review = vi.fn(async () => true);
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<Deployments load={load} review={review} />);
  await page.getByText("Deployments", { exact: true }).click();
  await expect.element(page.getByText("preview · Waiting for status")).toBeVisible();
  expect(document.body.textContent).not.toContain("Approve");
  expect(document.querySelector('a[href^="http:"]')).toBeNull();
});

it("confirms a rejection before submitting it", async () => {
  const review = vi.fn(async () => true);
  const load = async () => ({ deployments: [], pendingReviews: [{ runId: 7, environments: [{ id: 4, name: "production" }], canApprove: true }], truncated: false });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<Deployments load={load} review={review} />);
  await page.getByText("Deployments", { exact: true }).click();
  await page.getByRole("button", { name: "Reject" }).click();
  expect(review).not.toHaveBeenCalled();
  (page.getByRole("button", { name: "Confirm rejection" }).element() as HTMLButtonElement).focus();
  await userEvent.keyboard("{Enter}");
  expect(review).toHaveBeenCalledWith(7, [4], "rejected", "");
});

it("shows an unknown outcome and prevents a second submission", async () => {
  const review = vi.fn(async () => false);
  const load = async () => ({ deployments: [], pendingReviews: [{ runId: 7, environments: [{ id: 4, name: "production" }], canApprove: true }], truncated: false });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<Deployments load={load} review={review} />);
  await page.getByText("Deployments", { exact: true }).click();
  await page.getByRole("button", { name: "Approve" }).click();
  (page.getByRole("button", { name: "Confirm approval" }).element() as HTMLButtonElement).focus();
  await userEvent.keyboard("{Enter}");
  expect(review).toHaveBeenCalledOnce();
  root.render(<Deployments load={load} review={review} uncertain="The review may have been applied." />);
  await expect.element(page.getByRole("alert")).toHaveTextContent("The review may have been applied.");
  await expect.element(page.getByRole("button", { name: "Confirm approval" })).toBeDisabled();
  (page.getByRole("button", { name: "Cancel" }).element() as HTMLButtonElement).focus();
  await userEvent.keyboard("{Enter}");
  expect(review).toHaveBeenCalledOnce();
});

it("renders an unfamiliar provider status as text", async () => {
  const load = async () => ({ deployments: [{ id: 1, environment: "preview", state: "constructor", environmentUrl: null }], pendingReviews: [], truncated: false });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<Deployments load={load} />);
  await page.getByText("Deployments", { exact: true }).click();
  await expect.element(page.getByText("preview · constructor")).toBeVisible();
});

it("does not claim there are no deployments when the result is incomplete", async () => {
  const load = async () => ({ deployments: [], pendingReviews: [], truncated: true });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<Deployments load={load} />);
  await page.getByText("Deployments", { exact: true }).click();
  await expect.element(page.getByText("Some deployments or reviews may be missing.")).toBeVisible();
  expect(document.body.textContent).not.toContain("No deployments or pending reviews.");
});

it("shows a review refusal inside the confirmation dialog", async () => {
  const review = vi.fn(async () => false);
  const load = async () => ({ deployments: [], pendingReviews: [{ runId: 7, environments: [{ id: 4, name: "production" }], canApprove: true }], truncated: false });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<Deployments load={load} review={review} message="An earlier action failed" />);
  await page.getByText("Deployments", { exact: true }).click();
  await page.getByRole("button", { name: "Approve" }).click();
  expect(document.body.textContent).not.toContain("An earlier action failed");
  (page.getByRole("button", { name: "Confirm approval" }).element() as HTMLButtonElement).focus();
  await userEvent.keyboard("{Enter}");
  root.render(<Deployments load={load} review={review} message="Review was refused" />);
  await expect.element(page.getByRole("alert")).toHaveTextContent("Review was refused");
});

it("keeps a review comment for its environment and answer when the question is closed by accident", async () => {
  const load = async () => ({ deployments: [], pendingReviews: [{ runId: 7, environments: [{ id: 4, name: "production" }], canApprove: true }], truncated: false });
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const show = (head: string) => root!.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Deployments key={head} place="pr-1" load={load} review={async () => true} /></HostProvider>);
  const comment = page.getByRole("textbox", { name: "Comment (optional)" });
  show("a");
  await page.getByText("Deployments", { exact: true }).click();
  await page.getByRole("button", { name: "Approve" }).click();
  await comment.fill("After the freeze");
  await userEvent.keyboard("{Escape}");
  await expect.element(comment).not.toBeInTheDocument();
  await page.getByRole("button", { name: "Reject" }).click();
  await expect.element(comment).toHaveValue("");
  (page.getByRole("button", { name: "Cancel" }).element() as HTMLButtonElement).focus();
  await userEvent.keyboard("{Enter}");
  await expect.element(comment).not.toBeInTheDocument();
  // A new commit mounts the section anew.
  show("b");
  await page.getByText("Deployments", { exact: true }).click();
  await page.getByRole("button", { name: "Approve" }).click();
  await expect.element(comment).toHaveValue("After the freeze");
  client.close();
});

it("keeps a comment that was written after a review was sent", async () => {
  let done = (_ok: boolean) => {};
  const load = vi.fn(async () => ({ deployments: [], pendingReviews: [{ runId: 7, environments: [{ id: 4, name: "production" }], canApprove: true }], truncated: false }));
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  const show = (head: string) => root!.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Deployments key={head} place="pr-1" load={load} review={() => new Promise((resolve) => { done = resolve; })} /></HostProvider>);
  const comment = page.getByRole("textbox", { name: "Comment (optional)" });
  const open = async (head: string) => {
    show(head);
    await page.getByText("Deployments", { exact: true }).click();
    await page.getByRole("button", { name: "Approve" }).click();
  };
  await open("a");
  await comment.fill("Sent");
  (page.getByRole("button", { name: "Confirm approval" }).element() as HTMLButtonElement).focus();
  await userEvent.keyboard("{Enter}");
  await open("b");
  await comment.fill("Written later");
  // The end of a review reads the list again, after it dealt with the comment.
  const reads = load.mock.calls.length;
  done(true);
  await expect.poll(() => load.mock.calls.length).toBe(reads + 1);
  await expect.element(comment).toHaveValue("Written later");
  client.close();
});
