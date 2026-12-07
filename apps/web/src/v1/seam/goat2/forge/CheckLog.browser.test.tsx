import "../../../../app.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { PullRequestChecksList } from "./pullRequestPresentation";

let root: ReturnType<typeof createRoot> | undefined;
let container: HTMLDivElement | undefined;
afterEach(() => { root?.unmount(); container?.remove(); });
it("loads and displays a failed job log on demand", async () => {
  const load = vi.fn(async () => ({ log: "build failed: missing artifact", detail: null }));
  container = document.createElement("div"); document.body.append(container); root = createRoot(container);
  root.render(<PullRequestChecksList checks={[{ name: "build", status: "failure", description: null, url: "https://github.com/owner/repo/actions/runs/1/job/2" }]} onLoadLog={load} />);
  await page.getByRole("button", { name: "Show log" }).click();
  await expect.element(page.getByText("build failed: missing artifact")).toBeVisible();
  expect(load).toHaveBeenCalledTimes(1);
  await page.getByRole("button", { name: "Hide log" }).click();
  expect(document.body.textContent).not.toContain("build failed: missing artifact");
});
