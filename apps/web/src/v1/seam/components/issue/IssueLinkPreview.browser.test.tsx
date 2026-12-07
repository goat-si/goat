// Adapted from T3 Code IssueLinkPreview.tsx @1516df5c74da.
// Copyright (c) 2026 T3 Tools Inc. MIT License.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { Project } from "@goat2/contracts-rs";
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
const URL = "https://github.com/goat-si/goat/issues/4243";
const PROJECT = { id: "proj-goat", title: "goat", workspaceRoot: "/workspace/goat", defaultModelSelection: null, scripts: [], createdAt: "2026-12-01T00:00:00Z", updatedAt: "2026-12-01T00:00:00Z", deletedAt: null, repositoryIdentity: { canonicalKey: "github.com/goat-si/goat", locator: { source: "git-remote", remoteName: "origin", remoteUrl: "git@github.com:goat-si/goat.git" }, provider: "github", owner: "goat-si", name: "goat" } } as unknown as Project;
const cleanups: Array<() => void> = [];
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); });
it("shows an issue hover card in chat and keeps its browser link", async () => {
  await page.viewport(1000, 700);
  const world = demoWorld(); world.projects = [PROJECT];
  world.forgePullRequests = { host: "github.com", repository: "goat-si/goat", items: [], issues: [{ host: "github.com", repository: "goat-si/goat", number: 4243, url: URL, title: "Example issue", state: "open", stateReason: null, body: "Body", commentCount: 1, author: { login: "jun", name: "Jun", avatarUrl: null }, labels: [{ name: "bug", color: "ff0000" }], assignees: [] }] };
  const client = new HostClient(new FakeHost(world), { outbox: memoryStorage(), cache: null, demo: "test" });
  setGoat2HostProjects([PROJECT]);
  const box = document.createElement("div"); box.style.cssText = "width:640px;padding:40px 20px 260px"; document.body.append(box);
  const root = createRoot(box);
  cleanups.push(() => { act(() => root.unmount()); box.remove(); appAtomRegistry.set(timelineHostAtom, null); setGoat2HostProjects([]); client.close(); });
  await act(async () => { root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><ChatMarkdown text={`See ${URL} for details.`} cwd="/workspace/goat" environmentId={GOAT2_ENVIRONMENT_ID} /></V1Boundary></HostProvider>); });
  await act(async () => { appAtomRegistry.set(timelineHostAtom, client); });
  await expect.poll(() => box.querySelector<HTMLAnchorElement>('a[href="' + URL + '"]')).not.toBeNull();
  const link = box.querySelector<HTMLAnchorElement>('a[href="' + URL + '"]'); if (!link) throw new Error("missing issue link");
  await page.elementLocator(link).hover();
  const card = () => document.querySelector<HTMLElement>("[data-issue-preview]");
  await expect.poll(() => card()?.textContent ?? "", { timeout: 8000 }).toContain("Example issue");
  expect(card()?.textContent).toContain("#4243"); expect(card()?.textContent).toContain("bug"); expect(card()?.textContent).toContain("Jun (@jun)");
  expect(link.href).toBe(URL); expect(link.target).toBe("_blank");
  if (!world.forgePullRequests) throw new Error("missing demo scene");
  world.forgePullRequests.issues = [];
  const away = document.createElement("button"); away.textContent = "Move pointer away"; document.body.append(away);
  cleanups.push(() => away.remove());
  await page.getByRole("button", { name: "Move pointer away" }).hover();
  await expect.poll(() => card()).toBeNull();
  await page.elementLocator(link).hover();
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect(card()).toBeNull();
});


it("does not request an issue from an unconfigured host", async () => {
  const world = demoWorld(); world.projects = [PROJECT];
  world.forgePullRequests = { host: "github.com", repository: "goat-si/goat", items: [], issues: [] };
  const host = new FakeHost(world); const sent = vi.spyOn(host, "send");
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
  setGoat2HostProjects([PROJECT]);
  const box = document.createElement("div"); document.body.append(box); const root = createRoot(box);
  cleanups.push(() => { act(() => root.unmount()); box.remove(); appAtomRegistry.set(timelineHostAtom, null); setGoat2HostProjects([]); client.close(); });
  await act(async () => { root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><ChatMarkdown text="See https://unconfigured.example/team/repo/issues/9" cwd="/workspace/goat" environmentId={GOAT2_ENVIRONMENT_ID} /></V1Boundary></HostProvider>); });
  await act(async () => { appAtomRegistry.set(timelineHostAtom, client); });
  await page.getByRole("link", { name: /unconfigured/ }).hover();
  await new Promise((resolve) => setTimeout(resolve, 500));
  expect(sent.mock.calls.some(([frame]) => frame.type === "issue_get")).toBe(false);
  expect(document.querySelector("[data-issue-preview]")).toBeNull();
});
