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

it("chooses parent remote branches and permits a same-named fork head", async () => {
  const client = { listRefs: async (input: { limit?: number }) => ({ ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 3, refs: input.limit === 1 ? [] : [
    { name: "origin/main", remoteName: "origin" }, { name: "upstream/main", remoteName: "upstream" }, { name: "upstream/team/release", remoteName: "upstream" },
  ] } }) } as unknown as HostClient;
  const loadParent = async () => ({ repository: "fork/project", parent: "upstream/project", parentRemote: "upstream" });
  const changes: boolean[] = [];
  function Example() { const [targetParent, setTargetParent] = useState(false); return <PrBasePicker client={client} cwd="/repo" threadId="t1" head="main" value="" onChange={() => {}} loadParent={loadParent} targetParent={targetParent} onTargetParent={(value) => { changes.push(value); setTargetParent(value); }} />; }
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><Example /></V1Boundary>);
  await page.getByRole("checkbox", { name: "Create in upstream/project" }).click();
  await expect.element(page.getByRole("option", { name: "team/release" })).toBeInTheDocument();
  await expect.element(page.getByRole("option", { name: "main" })).toBeInTheDocument();
  expect(changes).toEqual([true]);
});

it("sends the selected parent target and base branch when creating", async () => {
  const sent: Array<{ prTargetParent?: boolean; prBaseBranch?: string }> = [];
  const base = createTestForgePort({ enabled: true, onGitAction: (action) => sent.push(action) });
  installForgePort({ ...base, supportsPrBaseSelection: () => true, supportsRepositoryParent: () => true, supportsForkCreate: () => true,
    getRepositoryParent: async () => ({ repository: "fork/project", parent: "upstream/project", parentRemote: "upstream" }),
  });
  const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }),
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: true }); return () => {}; },
    listRefs: async (input: { limit?: number }) => ({ ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 1, refs: input.limit === 1 ? [] : [{ name: "upstream/main", remoteName: "upstream" }] } }),
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create PR" }).click();
  await page.getByRole("checkbox", { name: "Create in upstream/project" }).click();
  await expect.element(page.getByRole("option", { name: "main" })).toBeInTheDocument();
  await page.getByRole("combobox", { name: "Base branch" }).selectOptions("main");
  await page.getByRole("button", { name: "Create PR", exact: true }).click();
  await expect.poll(() => sent.length).toBe(1);
  expect(sent[0]).toMatchObject({ prTargetParent: true, prBaseBranch: "main" });
});

it("explains when a parent has no local remote", async () => {
  const client = { listRefs: async () => ({ ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 0, refs: [] } }) } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><PrBasePicker client={client} cwd="/repo" threadId="t1" head="feature" value="" onChange={() => {}} loadParent={async () => ({ repository: "fork/project", parent: "upstream/project" })} onTargetParent={() => {}} /></V1Boundary>);
  await expect.element(page.getByText("Add a Git remote for the parent repository and fetch its branches to create there.")).toBeInTheDocument();
  expect(document.querySelector('[role="checkbox"]')).toBeNull();
});

it("does not show fork branches while parent branches are loading", async () => {
  let parentSelected = false; let release: (() => void) | undefined;
  const client = { listRefs: async (input: { limit?: number }) => {
    if (input.limit === 1) return { ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 0, refs: [] } };
    if (parentSelected) await new Promise<void>((resolve) => { release = resolve; });
    return { ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 2, refs: [{ name: "origin/fork-only", remoteName: "origin" }, { name: "upstream/main", remoteName: "upstream" }] } };
  } } as unknown as HostClient;
  const loadParent = async () => ({ repository: "fork/project", parent: "upstream/project", parentRemote: "upstream" });
  function Example() { const [targetParent, setTargetParent] = useState(false); return <PrBasePicker client={client} cwd="/repo" threadId="t1" head="feature" value="" onChange={() => {}} loadParent={loadParent} targetParent={targetParent} onTargetParent={(value) => { parentSelected = value; setTargetParent(value); }} />; }
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { release?.(); root.unmount(); el.remove(); };
  root.render(<V1Boundary><Example /></V1Boundary>);
  await expect.element(page.getByRole("option", { name: "fork-only" })).toBeInTheDocument();
  await page.getByRole("checkbox", { name: "Create in upstream/project" }).click();
  expect(document.querySelector('option[value="fork-only"]')).toBeNull();
  await expect.poll(() => !!release).toBe(true);
  release?.();
  await expect.element(page.getByRole("option", { name: "main" })).toBeInTheDocument();
});

it("creates against the parent on a supporting remote peer", async () => {
  const sent: Array<{ prTargetParent?: boolean; prBaseBranch?: string }> = [];
  const base = createTestForgePort({ enabled: true, onGitAction: (action) => sent.push(action) });
  installForgePort({ ...base, supportsPrBaseSelection: () => false, supportsRepositoryParent: () => false, supportsForkCreate: () => false,
    getRepositoryParent: async () => ({ repository: "fork/project", parent: "upstream/project", parentRemote: "upstream" }),
  });
  const client = { setDocumentHidden: () => {}, subscribe: () => () => {}, getSnapshot: () => ({ connection: "open", state: { cards: {} } }),
    command: async () => ({ ok: true, value: { machineNewThreadOptions: { repositoryParent: true, createPrFork: true } } }),
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: true }); return () => {}; },
    listRefs: async (input: { limit?: number }) => ({ ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 1, refs: input.limit === 1 ? [] : [{ name: "upstream/main", remoteName: "upstream" }] } }),
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId={threadKey("t1", { nodeId: "peer" })} gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create PR" }).click();
  await page.getByRole("checkbox", { name: "Create in upstream/project" }).click();
  await expect.element(page.getByRole("option", { name: "main" })).toBeInTheDocument();
  await page.getByRole("combobox", { name: "Base branch" }).selectOptions("main");
  await page.getByRole("button", { name: "Create PR", exact: true }).click();
  await expect.poll(() => sent.length).toBe(1);
  expect(sent[0]).toMatchObject({ prTargetParent: true, prBaseBranch: "main" });
});

it("does not silently create in the fork if parent capability disappears", async () => {
  let supported = true; const sent: unknown[] = [];
  const base = createTestForgePort({ enabled: true, onGitAction: (action) => sent.push(action) });
  installForgePort({ ...base, supportsPrBaseSelection: () => true, supportsRepositoryParent: () => true, supportsForkCreate: () => supported,
    getRepositoryParent: async () => ({ repository: "fork/project", parent: "upstream/project", parentRemote: "upstream" }),
  });
  const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }),
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: true }); return () => {}; },
    listRefs: async (input: { limit?: number }) => ({ ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 1, refs: input.limit === 1 ? [] : [{ name: "upstream/main", remoteName: "upstream" }] } }),
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create PR" }).click();
  await page.getByRole("checkbox", { name: "Create in upstream/project" }).click();
  supported = false;
  await page.getByRole("textbox", { name: "Pull request title" }).fill("Fork change");
  await page.getByRole("button", { name: "Create PR", exact: true }).click();
  expect(sent).toEqual([]);
});
