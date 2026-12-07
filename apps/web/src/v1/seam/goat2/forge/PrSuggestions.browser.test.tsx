import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page } from "vitest/browser";
import { PullRequestMarkdown } from "../../../components/pullRequest/PullRequestMarkdown";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { V1Boundary } from "../../V1Boundary";

it("renders two review suggestions separately and leaves ordinary fences alone", async () => {
  const box = document.createElement("div"); document.body.append(box);
  const root = createRoot(box);
  try {
    root.render(<V1Boundary><PullRequestMarkdown cwd="/repo" environmentId={GOAT2_ENVIRONMENT_ID} suggestions text={'```suggestion\nfirst\n```\n\n```suggestion\nsecond\n```\n\n```js\nordinary\n```'} /></V1Boundary>);
    await expect.element(page.getByText("Suggested change").first()).toBeVisible();
    expect(box.querySelectorAll("[data-suggestion]")).toHaveLength(2);
    expect(box.textContent).toContain("ordinary");
  } finally { root.unmount(); box.remove(); }
});
