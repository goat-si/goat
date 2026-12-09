import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { ThreadCardPullRequest } from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort } from "./forgeUi.fixtures.ts";
import { V1ThreadPrChip } from "./V1ThreadPrChip.tsx";

// The details card lists a thread's linked pull requests newest first: an oldest-first card from the host (links made
// #4242 -> #4300 -> #4365) renders #4365 on top (devlog 2026-12-09-pr-card-modifier-click-external-browser).

const host = vi.hoisted(() => ({ client: null as HostClient | null }));
vi.mock("../../../../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => host.client }));

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  installForgePort(null);
  host.client = null;
});

function cardPr(number: number, day: number): ThreadCardPullRequest {
  return {
    host: "github.com",
    repository: "goat-si/goat",
    number,
    url: `https://github.com/goat-si/goat/pull/${number}`,
    state: "merged",
    title: `Linked pull request ${number}`,
    headBranch: `feat/${number}`,
    baseBranch: "goat2",
    isDraft: false,
    linkedAt: `2026-12-0${day}T08:00:00Z`,
  } as ThreadCardPullRequest;
}

it("renders the newest linked pull request first in the details card", async () => {
  const card = { id: "card-thread", pullRequests: [cardPr(4242, 1), cardPr(4300, 2), cardPr(4365, 3)] };
  host.client = {
    subscribe: () => () => {},
    getSnapshot: () => ({ state: { cards: { "card-thread": card } } }),
  } as unknown as HostClient;
  installForgePort(createTestForgePort({ enabled: true }));
  const node = document.createElement("div");
  document.body.append(node);
  const root = createRoot(node);
  root.render(
    <V1Boundary>
      <div data-order-shot="" className="w-[320px] bg-background p-3">
        <V1ThreadPrChip layout="rows" threadId="card-thread" cwd="/repo" onOpenPullRequest={() => {}} />
      </div>
    </V1Boundary>,
  );
  cleanups.push(() => {
    root.unmount();
    node.remove();
  });
  await expect.poll(() => document.querySelector("[data-thread-pr-show-more]")).toBeTruthy();
  document.querySelector<HTMLButtonElement>("[data-thread-pr-show-more]")!.click();
  await expect.poll(() => document.querySelectorAll("[data-thread-pr-row]").length).toBe(3);
  const shot = document.querySelector<HTMLElement>("[data-order-shot]")!;
  await page.screenshot({ element: shot, path: `../../../../../../../.vitest/pr-linked-order-${import.meta.env.VITE_SHOT_LABEL ?? "after"}.png` });
  const numbers = [...document.querySelectorAll("[data-thread-pr-row]")].map((row) => row.getAttribute("data-thread-pr-row"));
  expect(numbers).toEqual(["4365", "4300", "4242"]);
});

