import "../../../../app.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import { PullRequestChecksList } from "./pullRequestPresentation";

let root: ReturnType<typeof createRoot> | undefined;
let container: HTMLDivElement | undefined;
afterEach(() => { root?.unmount(); container?.remove(); });

it("marks checks the base branch requires and leaves unknown or optional checks unmarked", async () => {
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(
    <PullRequestChecksList
      checks={[
        { name: "build", status: "failure", description: null, url: null, required: true },
        { name: "lint", status: "success", description: null, url: null, required: false },
        { name: "docs", status: "pending", description: null, url: null },
      ]}
    />,
  );
  await expect.element(page.getByText("build")).toBeVisible();
  const badges = Array.from(document.querySelectorAll("[data-pr-check-required]"));
  expect(badges).toHaveLength(1);
  expect(badges[0]?.textContent).toBe("Required");
  expect(badges[0]?.closest("li")?.textContent).toContain("build");
  expect(document.body.textContent).not.toContain("Expected — waiting for status");
});

it("shows an unreported required context as expected and pending", async () => {
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<PullRequestChecksList checks={[{ name: "build", status: "success", description: null, url: null }]} requiredContexts={["build", "deploy"]} />);
  await expect.element(page.getByText("deploy")).toBeVisible();
  expect(document.body.textContent).toContain("Expected — waiting for status");
  await page.getByRole("button", { name: "Show all (2)" }).click();
  expect(document.querySelectorAll("[data-pr-check-required]")).toHaveLength(2);
});

it("does not count an explicitly non-required namesake as the required context", async () => {
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<PullRequestChecksList checks={[{ name: "build", status: "success", description: null, url: null, required: false }]} requiredContexts={["build"]} />);
  await expect.element(page.getByText("Expected — waiting for status")).toBeVisible();
  expect(document.querySelectorAll("[data-pr-check-required]")).toHaveLength(1);
});

it("does not accept an unproven or wrong-app same-named status for an app-scoped requirement", async () => {
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  const checks = [{ name: "build", status: "success" as const, description: null, url: null }];
  root.render(<PullRequestChecksList checks={checks} requiredPolicy={{ state: "complete", contexts: [{ name: "build", appId: 42 }], checkApps: [] }} />);
  await expect.element(page.getByText("Expected — waiting for status")).toBeVisible();
});
