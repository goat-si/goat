import { useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { HostClient } from "../../../../host/client";
import { HostProvider } from "../../../../host/HostProvider";
import { threadKey } from "../../../../host/threadIdentity";
import { V1Boundary } from "../../V1Boundary";
import { PrBasePicker } from "./PrBasePicker";
import { V1GitActionsControl } from "./V1GitActionsControl";
import { installForgePort } from "./forgePort";
import { createTestForgePort } from "./forgeUi.fixtures";

let cleanup = () => {};
afterEach(() => { cleanup(); installForgePort(null); });

it("lists only base remote branches, excludes the head, and searches", async () => {
  const listRefs = vi.fn(async (input: { query?: string; limit?: number }) => ({ ok: true, value: {
    isRepo: true, hasPrimaryRemote: true, primaryRemote: "upstream", nextCursor: null, totalCount: 3,
    refs: input.limit !== 1 ? [
      { name: "upstream/main", remoteName: "upstream" },
      { name: "upstream/team/release", remoteName: "upstream" },
      { name: "upstream/topic", remoteName: "upstream" },
      { name: "origin/wrong", remoteName: "origin" },
    ].filter((ref) => ref.name.includes(input.query ?? "")) : [],
  } }));
  const client = { listRefs } as unknown as HostClient;
  function Example() {
    const [value, setValue] = useState("");
    return <PrBasePicker client={client} cwd="/repo" threadId="t1" head="topic" value={value} onChange={setValue} />;
  }
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><Example /></V1Boundary>);
  await expect.element(page.getByRole("option", { name: "main" })).toBeInTheDocument();
  expect(document.querySelector('option[value="topic"]')).toBeNull();
  expect(document.querySelector('option[value="wrong"]')).toBeNull();
  await page.getByRole("combobox", { name: "Base branch" }).selectOptions("main");
  expect((document.querySelector("select") as HTMLSelectElement).value).toBe("main");
  await page.getByPlaceholder("Search base branches").fill("release");
  await expect.element(page.getByRole("option", { name: "team/release" })).toBeInTheDocument();
  await expect.poll(() => listRefs.mock.calls.some(([input]) => input.query === "release")).toBe(true);
});

it("searches later bounded pages when another remote appears first", async () => {
  const listRefs = vi.fn(async (input: { limit?: number; cursor?: number }) => ({ ok: true, value: {
    isRepo: true, hasPrimaryRemote: true, primaryRemote: "upstream", totalCount: 201,
    nextCursor: input.limit === 1 || input.cursor === 200 ? null : 200,
    refs: input.limit === 1 ? [] : input.cursor === 200
      ? [{ name: "upstream/team/release", remoteName: "upstream" }]
      : [{ name: "other/release", remoteName: "other" }],
  } }));
  const client = { listRefs } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><PrBasePicker client={client} cwd="/repo" threadId="t1" head="topic" value="" onChange={() => {}} /></V1Boundary>);
  await expect.element(page.getByRole("option", { name: "team/release" })).toBeInTheDocument();
  expect(listRefs.mock.calls.some(([input]) => input.cursor === 200)).toBe(true);
});

it.each([true, false])("sends a base only when the host supports it (%s)", async (supported) => {
  const sent: Array<{ prBaseBranch?: string }> = [];
  const base = createTestForgePort({ enabled: true, onGitAction: (action) => sent.push(action) });
  installForgePort({ ...base, supportsPrBaseSelection: () => supported });
  const client = {
    setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }),
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: true }); return () => {}; },
    listRefs: async () => ({ ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 1, refs: [{ name: "origin/main", remoteName: "origin" }] } }),
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create PR" }).click();
  if (supported) {
    await expect.element(page.getByRole("option", { name: "main" })).toBeInTheDocument();
    await page.getByRole("combobox", { name: "Base branch" }).selectOptions("main");
  } else {
    expect(document.querySelector('select[aria-label="Base branch"]')).toBeNull();
  }
  await page.getByRole("button", { name: "Create PR", exact: true }).click();
  await expect.poll(() => sent.length).toBe(1);
  expect(sent[0]?.prBaseBranch).toBe(supported ? "main" : undefined);
});

it("does not offer the local host capability to a remote thread without a loaded card", async () => {
  const listRefs = vi.fn(async () => ({ ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 1, refs: [{ name: "origin/main", remoteName: "origin" }] } }));
  const base = createTestForgePort({ enabled: true });
  installForgePort({ ...base, supportsPrBaseSelection: () => true });
  const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }), listRefs,
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: true }); return () => {}; },
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId={threadKey("t1", { nodeId: "peer" })} gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create PR" }).click();
  await expect.element(page.getByRole("heading", { name: "Create PR" })).toBeVisible();
  expect(document.querySelector('select[aria-label="Base branch"]')).toBeNull();
  expect(listRefs).not.toHaveBeenCalled();
});

it("shows the authoritative fork parent when the host reports one", async () => {
  const client = { listRefs: async () => ({ ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 0, refs: [] } }) } as unknown as HostClient;
  const loadParent = vi.fn(async () => ({ repository: "fork/project", parent: "upstream/project" }));
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><PrBasePicker client={client} cwd="/repo" threadId="t1" head="topic" value="" onChange={() => {}} loadParent={loadParent} /></V1Boundary>);
  await expect.element(page.getByText("Forked from upstream/project")).toBeInTheDocument();
  expect(loadParent).toHaveBeenCalledWith({ cwd: "/repo", threadId: "t1" });
});

it("loads fork metadata from a capable host when opening create PR", async () => {
  const loadParent = vi.fn(async () => ({ repository: "fork/project", parent: "upstream/project" }));
  const base = createTestForgePort({ enabled: true });
  installForgePort({ ...base, supportsPrBaseSelection: () => true, supportsRepositoryParent: () => true, getRepositoryParent: loadParent });
  const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }),
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: true }); return () => {}; },
    listRefs: async () => ({ ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 0, refs: [] } }),
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create PR" }).click();
  await expect.element(page.getByText("Forked from upstream/project")).toBeInTheDocument();
  expect(loadParent).toHaveBeenCalledWith({ cwd: "/repo", threadId: "t1" });
});

it("offers parent metadata for a supporting remote machine", async () => {
  const loadParent = vi.fn(async () => ({ repository: "fork/project", parent: "upstream/project" }));
  const base = createTestForgePort({ enabled: true });
  installForgePort({ ...base, supportsRepositoryParent: () => false, getRepositoryParent: loadParent });
  const command = vi.fn(async () => ({ ok: true, value: { machineNewThreadOptions: { repositoryParent: true } } }));
  const client = { setDocumentHidden: () => {}, subscribe: () => () => {}, getSnapshot: () => ({ connection: "open", state: { cards: {} } }), command,
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: true }); return () => {}; },
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId={threadKey("t1", { nodeId: "peer" })} gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create PR" }).click();
  await expect.element(page.getByText("Forked from upstream/project")).toBeInTheDocument();
  expect(loadParent).toHaveBeenCalled();
});

it("does not request GitHub fork metadata for a known GitLab remote", async () => {
  const loadParent = vi.fn(async () => ({ repository: "fork/project", parent: null }));
  const base = createTestForgePort({ enabled: true });
  installForgePort({ ...base, supportsPrBaseSelection: () => true, supportsRepositoryParent: () => true, getRepositoryParent: loadParent,
    getGitStatus: async (input) => ({ ...await base.getGitStatus(input), sourceControlProvider: { kind: "gitlab", name: "GitLab", baseUrl: "https://gitlab.com" } }),
  });
  const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }),
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: true }); return () => {}; },
    listRefs: async () => ({ ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 1, refs: [{ name: "origin/main", remoteName: "origin" }] } }),
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create MR" }).click();
  await expect.element(page.getByRole("option", { name: "main" })).toBeInTheDocument();
  expect(loadParent).not.toHaveBeenCalled();
});
