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
});
