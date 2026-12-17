import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { V1Boundary } from "../V1Boundary.tsx";
import { PR_OPEN } from "./forgeUi.fixtures.ts";
import { V1ThreadPrRows } from "./V1ThreadPrRows.tsx";

// The details card PR row tooltip carries the platform hint for opening the PR in the system browser
// (devlog 2026-12-09-pr-card-modifier-click-external-browser).

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
});

it("shows the Cmd/Ctrl+click hint under the PR row tooltip", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  root.render(
    <V1Boundary>
      <div data-hint-shot="" className="w-[320px] bg-background p-3 pt-24">
        <V1ThreadPrRows
          pullRequests={[PR_OPEN, { ...PR_OPEN, number: 7713, title: "Second linked PR", url: "https://github.com/goat-si/goat/pull/7713" }]}
          detailsByKey={{}}
          onOpenPullRequest={() => {}}
        />
      </div>
    </V1Boundary>,
  );
  cleanups.push(() => {
    root.unmount();
    host.remove();
  });
  // Vitest reuses the tab and pointer across files. Start outside the trigger so Base UI
  // sees a fresh pointer entry and mouse movement before its hover rest delay.
  await userEvent.hover(page.getByRole("button", { name: "Show 1 more" }));
  const row = page.getByRole("button", { name: /#7712 .*S12 forge UI slice/ });
  await userEvent.hover(row);
  const hint = page.getByText(/^(⌘|Ctrl)\+click to open in your browser$/);
  await expect.element(hint, { timeout: 5000 }).toBeVisible();
  expect(hint.element().matches("[data-pr-system-browser-hint]")).toBe(true);
  await page.screenshot({ path: "../../../../.vitest/pr-modifier-click-hint.png" });
});

