// React Compiler compiles PublishRepositoryDialog since batch 2 of the bailout cleanup (devlog
// 2026-12-09-web-react-compiler-bailouts-batch2); its publish handler lives outside the component with the same order.
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { ForgeProviderStatus, PublishRepositoryResult } from "@goat2/contracts-rs";
import { V1Boundary } from "../V1Boundary";
import type { ForgePort } from "./forgePort";
import { PublishRepositoryDialog } from "./PublishRepositoryDialog";

let cleanup = () => {};
afterEach(() => cleanup());

const github = {
  kind: "github", label: "GitHub", status: "available", version: "2.60.0", installHint: "", detail: null,
  auth: { status: "authenticated", account: "octo", host: "github.com", detail: null },
  publishAuth: { status: "authenticated", account: "octo", host: "github.com", detail: null },
} as unknown as ForgeProviderStatus;

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

function mount(publishRepository: ForgePort["publishRepository"], onPublished: () => void) {
  const port = { listProviders: async () => [github], publishRepository } as unknown as ForgePort;
  const el = document.createElement("div");
  document.body.append(el);
  const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><PublishRepositoryDialog open onOpenChange={() => {}} port={port} cwd="/repo" threadId="t1" onPublished={onPublished} openLink={async () => {}} /></V1Boundary>);
}

async function startPublish() {
  await expect.element(page.getByRole("button", { name: "Next" })).toBeEnabled();
  await userEvent.click(page.getByRole("button", { name: "Next" }));
  await page.getByLabelText("Repository").fill("octo/demo");
  await userEvent.click(page.getByRole("button", { name: "Publish", exact: true }));
}

it("publishes once while a publish is in flight, then shows the result", async () => {
  const answer = deferred<PublishRepositoryResult>();
  const publishRepository = vi.fn<NonNullable<ForgePort["publishRepository"]>>(() => answer.promise);
  const onPublished = vi.fn();
  mount(publishRepository, onPublished);
  await startPublish();
  await expect.element(page.getByRole("status")).toHaveTextContent("Publishing repository to GitHub...");
  const busy = page.getByRole("button", { name: "Publishing..." });
  await expect.element(busy).toBeDisabled();
  expect(publishRepository).toHaveBeenCalledTimes(1);
  expect(publishRepository.mock.calls[0]?.[0]).toMatchObject({ cwd: "/repo", provider: "github", repository: "octo/demo", expectedAccount: "octo", visibility: "private", remoteName: "origin", protocol: "ssh", threadId: "t1" });
  answer.resolve({ status: "pushed", repository: { nameWithOwner: "octo/demo" }, branch: "main", remoteName: "origin" } as unknown as PublishRepositoryResult);
  await expect.element(page.getByRole("heading", { name: "Repository published" })).toBeVisible();
  expect(onPublished).toHaveBeenCalledTimes(1);
});

it("clears the pending state after a failed publish and offers to resume", async () => {
  const answer = deferred<PublishRepositoryResult>();
  const publishRepository = vi.fn<NonNullable<ForgePort["publishRepository"]>>(() => answer.promise);
  const onPublished = vi.fn();
  mount(publishRepository, onPublished);
  await startPublish();
  await expect.element(page.getByRole("button", { name: "Publishing..." })).toBeDisabled();
  answer.reject(new Error("Repository already exists"));
  await expect.element(page.getByRole("alert")).toHaveTextContent("Repository already exists");
  await expect.element(page.getByRole("button", { name: "Resume publishing" })).toBeEnabled();
  expect(page.getByRole("status").query()).toBeNull();
  expect(onPublished).toHaveBeenCalledTimes(1);
  expect(publishRepository).toHaveBeenCalledTimes(1);
});

it("folds the advanced options open and closed with DisclosureFold, no height measuring", async () => {
  mount(vi.fn<NonNullable<ForgePort["publishRepository"]>>(), vi.fn());
  await expect.element(page.getByRole("button", { name: "Next" })).toBeEnabled();
  await userEvent.click(page.getByRole("button", { name: "Next" }));
  const toggle = page.getByRole("button", { name: "Advanced" });
  await expect.element(toggle).toHaveAttribute("aria-expanded", "false");
  await expect.element(toggle).toHaveAttribute("aria-controls", "publish-advanced-options");
  const fold = document.getElementById("publish-advanced-options");
  expect(fold?.getAttribute("data-goat-disclosure")).toBe("closed");
  expect(fold?.hasAttribute("inert")).toBe(true);
  expect(getComputedStyle(fold as HTMLElement).transitionProperty).toContain("grid-template-rows");
  expect(page.getByLabelText("Remote").query()).toBeNull();

  await userEvent.click(toggle);
  await expect.element(toggle).toHaveAttribute("aria-expanded", "true");
  expect(fold?.getAttribute("data-goat-disclosure")).toBe("open");
  expect(fold?.hasAttribute("inert")).toBe(false);
  await expect.element(page.getByLabelText("Remote")).toBeVisible();
});
