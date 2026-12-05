// Lane goat2_pr_presentation_parity S5: a pull request link in a message gets GOAT 1's hover card (v1 ChatMarkdown.tsx:1147,
// pullRequest/PullRequestLinkPreview.tsx @916b5ccc1b2): repository, #number, state glyph and word, title, author.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import type { Project, PullRequestSummary } from "@goat2/contracts-rs";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import ChatMarkdown from "../../../components/ChatMarkdown";
import { appAtomRegistry } from "../../../rpc/atomRegistry";
import { GOAT2_ENVIRONMENT_ID } from "../../goat2/environment.ts";
import { setGoat2HostProjects } from "../../goat2/newThreadDraft.ts";
import { timelineHostAtom } from "../../goat2/timeline/hostItems.ts";
import { V1Boundary } from "../../V1Boundary";
import "../../../../app.css";

const PR: PullRequestSummary = {
  host: "github.com", repository: "goat-si/goat", number: 4242, url: "https://github.com/goat-si/goat/pull/4242",
  state: "merged", title: "fix: the hover card shows the pull request", headBranch: "lane", baseBranch: "goat2", isDraft: false,
  updatedAt: "2026-12-05T01:00:00Z", syncedAt: "2026-12-05T01:00:00Z", author: { login: "jun", name: "Jun", avatarUrl: null },
};
const PROJECT = {
  id: "proj-goat", title: "goat", workspaceRoot: "/workspace/goat", defaultModelSelection: null, scripts: [],
  createdAt: "2026-12-01T00:00:00Z", updatedAt: "2026-12-01T00:00:00Z", deletedAt: null,
  repositoryIdentity: { canonicalKey: "github.com/goat-si/goat", locator: { source: "git-remote", remoteName: "origin", remoteUrl: "git@github.com:goat-si/goat.git" }, provider: "github", owner: "goat-si", name: "goat" },
} as unknown as Project;

const cleanups: Array<() => void> = [];
afterEach(() => { for (const c of cleanups.splice(0)) c(); });

it("shows GOAT 1's hover card for a pull request link in a message", async () => {
  await page.viewport(1000, 700);
  const world = demoWorld();
  world.projects = [PROJECT];
  world.forgePullRequests = { host: "github.com", repository: "goat-si/goat", items: [PR] };
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: "test" });
  setGoat2HostProjects([PROJECT]);
  const box = document.createElement("div"); box.style.cssText = "width:640px;padding:40px 20px 260px"; document.body.append(box);
  const root = createRoot(box);
  cleanups.push(() => { act(() => root.unmount()); box.remove(); appAtomRegistry.set(timelineHostAtom, null); setGoat2HostProjects([]); client.close(); });
  await act(async () => {
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary>
      <ChatMarkdown text={"Merged in " + PR.url + " after review."} cwd="/workspace/goat" environmentId={GOAT2_ENVIRONMENT_ID} />
    </V1Boundary></HostProvider>);
  });
  // The timeline installs its host in a layout effect, after the first markdown render (V1ThreadTimeline.tsx): the
  // link must still get its card once the host and its forge capability arrive.
  await act(async () => { appAtomRegistry.set(timelineHostAtom, client); });
  const link = await expect.poll(() => box.querySelector<HTMLAnchorElement>('a[href="' + PR.url + '"]')).not.toBeNull().then(() => box.querySelector<HTMLAnchorElement>('a[href="' + PR.url + '"]')!);
  await page.elementLocator(link).hover();
  const card = () => document.querySelector<HTMLElement>("[data-pull-request-preview]");
  await expect.poll(() => card()?.textContent ?? "", { timeout: 8000 }).toContain(PR.title);
  expect(card()!.textContent).toContain("goat-si/goat");
  expect(card()!.textContent).toContain("#4242");
  expect(card()!.textContent).toContain("Merged");
  expect(card()!.textContent).toContain("Jun (@jun)");
  expect(card()!.querySelector("svg.text-pr-merged")).not.toBeNull();
  // Drawn in the v1 portal root, so v1's card styles apply (seam base-ui/preview-card.ts).
  expect(card()!.closest("[data-v1-portal]")).not.toBeNull();
  await page.screenshot({ path: "../../../../../../.vitest/pr-presentation-link-preview.png" });
});
