import { useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { V1Boundary } from "../../V1Boundary";
import { PrTemplatePicker, type PrTemplateChoice } from "./PrTemplatePicker";
import type { HostClient } from "../../../../host/client";
import { HostProvider } from "../../../../host/HostProvider";
import { threadKey } from "../../../../host/threadIdentity";
import { V1GitActionsControl } from "./V1GitActionsControl";
import { installForgePort, type ForgeGitActionInput } from "./forgePort";
import { createTestForgePort } from "./forgeUi.fixtures";

let cleanup = () => {};
afterEach(() => { cleanup(); installForgePort(null); });

it("loads choices for the base and returns the selected committed body", async () => {
  const load = vi.fn(async ({ baseBranch }: { baseBranch?: string }) => [
    { path: `.github/PULL_REQUEST_TEMPLATE/${baseBranch}.md`, body: `body for ${baseBranch}` },
    { path: ".github/pull_request_template.md", body: "default" },
  ]);
  let selected: PrTemplateChoice | null = null;
  function Example() {
    const [base, setBase] = useState("main");
    const [value, setValue] = useState("");
    return <><button onClick={() => { setBase("release"); setValue(""); }}>Change base</button>
      <PrTemplatePicker base={base} cwd="/repo" threadId="t1" load={load} value={value} onChange={(choice) => { selected = choice; setValue(choice?.path ?? ""); }} />
    </>;
  }
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><Example /></V1Boundary>);
  await expect.element(page.getByRole("option", { name: ".github/PULL_REQUEST_TEMPLATE/main.md" })).toBeInTheDocument();
  await page.getByRole("combobox", { name: "Pull request template" }).selectOptions(".github/PULL_REQUEST_TEMPLATE/main.md");
  expect(selected).toEqual({ path: ".github/PULL_REQUEST_TEMPLATE/main.md", body: "body for main" });
  await page.getByRole("button", { name: "Change base" }).click();
  await expect.element(page.getByRole("option", { name: ".github/PULL_REQUEST_TEMPLATE/release.md" })).toBeInTheDocument();
  expect(load).toHaveBeenCalledWith({ cwd: "/repo", threadId: "t1", baseBranch: "release" });
});

it("shows the host's size-limit explanation", async () => {
  const load = async () => { throw new Error("A pull request template exceeds the 8000-byte limit."); };
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<V1Boundary><PrTemplatePicker base="main" cwd="/repo" threadId="t1" load={load} value="" onChange={() => {}} /></V1Boundary>);
  await expect.element(page.getByRole("alert")).toHaveTextContent("A pull request template exceeds the 8000-byte limit.");
});

it.each([
  { generation: true, edit: null },
  { generation: false, edit: null },
  { generation: true, edit: "Edited body" },
  { generation: true, edit: "" },
])("seeds the create action (generation=$generation, edit=$edit)", async ({ generation, edit }) => {
  const sent: ForgeGitActionInput[] = [];
  const base = createTestForgePort({ enabled: true, onGitAction: (action) => sent.push(action) });
  installForgePort({ ...base, supportsPrTemplates: () => true, getPrTemplates: async () => [
    { path: ".github/PULL_REQUEST_TEMPLATE/bug.md", body: "## Bug details" },
    { path: ".github/PULL_REQUEST_TEMPLATE/feature.md", body: "## Feature" },
  ] });
  const client = {
    setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }),
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: generation }); return () => {}; },
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create PR" }).click();
  await expect.element(page.getByRole("option", { name: ".github/PULL_REQUEST_TEMPLATE/bug.md" })).toBeInTheDocument();
  await page.getByRole("combobox", { name: "Pull request template" }).selectOptions(".github/PULL_REQUEST_TEMPLATE/bug.md");
  await expect.element(page.getByRole("textbox", { name: "Pull request description" })).toHaveValue("## Bug details");
  if (edit !== null) await page.getByRole("textbox", { name: "Pull request description" }).fill(edit);
  if (!generation) await page.getByRole("textbox", { name: "Pull request title" }).fill("Fix the bug");
  await page.getByRole("button", { name: "Create PR", exact: true }).click();
  await expect.poll(() => sent.length).toBe(1);
  expect(sent[0]?.prTemplatePath).toBe(".github/PULL_REQUEST_TEMPLATE/bug.md");
  expect(sent[0]?.prBody).toBe(edit !== null ? edit : generation ? undefined : "## Bug details");
});

it("does not use local template capability for an unresolved remote thread", async () => {
  const getPrTemplates = vi.fn(async () => [{ path: ".github/pull_request_template.md", body: "Body" }]);
  const base = createTestForgePort({ enabled: true });
  installForgePort({ ...base, supportsPrTemplates: () => true, getPrTemplates });
  const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }),
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: true }); return () => {}; },
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId={threadKey("t1", { nodeId: "peer" })} gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create PR" }).click();
  await expect.element(page.getByRole("heading", { name: "Create PR" })).toBeVisible();
  expect(document.querySelector('select[aria-label="Pull request template"]')).toBeNull();
  expect(getPrTemplates).not.toHaveBeenCalled();
});

it("offers templates when the remote machine advertises support", async () => {
  const getPrTemplates = vi.fn(async () => [{ path: ".github/pull_request_template.md", body: "Remote body" }]);
  const base = createTestForgePort({ enabled: true });
  installForgePort({ ...base, supportsPrTemplates: () => true, getPrTemplates });
  const command = vi.fn(async () => ({ ok: true, value: { machineNewThreadOptions: { prTemplates: true } } }));
  const client = { setDocumentHidden: () => {}, subscribe: () => () => {}, getSnapshot: () => ({ connection: "open", state: { cards: {} } }), command,
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: true }); return () => {}; },
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId={threadKey("t1", { nodeId: "peer" })} gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create PR" }).click();
  await expect.element(page.getByRole("option", { name: ".github/pull_request_template.md" })).toBeInTheDocument();
  expect(getPrTemplates).toHaveBeenCalled();
});

it("keeps a manually edited body when the user switches templates", async () => {
  const sent: ForgeGitActionInput[] = [];
  const base = createTestForgePort({ enabled: true, onGitAction: (action) => sent.push(action) });
  installForgePort({ ...base, supportsPrTemplates: () => true, getPrTemplates: async () => [
    { path: ".github/PULL_REQUEST_TEMPLATE/bug.md", body: "Bug template" },
    { path: ".github/PULL_REQUEST_TEMPLATE/feature.md", body: "Feature template" },
  ] });
  const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }),
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: true }); return () => {}; },
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create PR" }).click();
  await expect.element(page.getByRole("option", { name: ".github/PULL_REQUEST_TEMPLATE/bug.md" })).toBeInTheDocument();
  const picker = page.getByRole("combobox", { name: "Pull request template" });
  await picker.selectOptions(".github/PULL_REQUEST_TEMPLATE/bug.md");
  await page.getByRole("textbox", { name: "Pull request description" }).fill("My edits");
  await picker.selectOptions(".github/PULL_REQUEST_TEMPLATE/feature.md");
  await expect.element(page.getByRole("textbox", { name: "Pull request description" })).toHaveValue("My edits");
  await page.getByRole("button", { name: "Create PR", exact: true }).click();
  await expect.poll(() => sent.length).toBe(1);
  expect(sent[0]?.prBody).toBe("My edits");
});

it.each([true, false])("loads and submits a template from the selected fork parent (generation=%s)", async (generation) => {
  const sent: ForgeGitActionInput[] = [];
  const load = vi.fn(async (input: { targetParent?: boolean }) => input.targetParent
    ? [{ path: ".github/PULL_REQUEST_TEMPLATE/parent.md", body: "Parent template" }]
    : [{ path: ".github/PULL_REQUEST_TEMPLATE/fork.md", body: "Fork template" }]);
  const base = createTestForgePort({ enabled: true, onGitAction: (action) => sent.push(action) });
  installForgePort({ ...base, supportsPrBaseSelection: () => true, supportsPrTemplates: () => true,
    supportsRepositoryParent: () => true, supportsForkCreate: () => true,
    getRepositoryParent: async () => ({ repository: "fork/project", parent: "upstream/project", parentRemote: "upstream" }),
    getPrTemplates: load,
  });
  const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }),
    watchHostStatus: (callback: (status: { gitTextGeneration: boolean }) => void) => { callback({ gitTextGeneration: generation }); return () => {}; },
    listRefs: async (input: { limit?: number }) => ({ ok: true, value: { isRepo: true, hasPrimaryRemote: true, primaryRemote: "origin", nextCursor: null, totalCount: 1, refs: input.limit === 1 ? [] : [{ name: "upstream/main", remoteName: "upstream" }] } }),
  } as unknown as HostClient;
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { root.unmount(); el.remove(); };
  root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="toolbar" /></V1Boundary></HostProvider>);
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Create PR" }).click();
  await expect.element(page.getByRole("option", { name: ".github/PULL_REQUEST_TEMPLATE/fork.md" })).toBeInTheDocument();
  await page.getByRole("checkbox", { name: "Create in upstream/project" }).click();
  await expect.element(page.getByRole("option", { name: ".github/PULL_REQUEST_TEMPLATE/parent.md" })).toBeInTheDocument();
  await page.getByRole("combobox", { name: "Pull request template" }).selectOptions(".github/PULL_REQUEST_TEMPLATE/parent.md");
  if (!generation) await page.getByRole("textbox", { name: "Pull request title" }).fill("Parent fix");
  await page.getByRole("button", { name: "Create PR", exact: true }).click();
  await expect.poll(() => sent.length).toBe(1);
  expect(load).toHaveBeenCalledWith(expect.objectContaining({ targetParent: true }));
  expect(sent[0]).toMatchObject({ prTargetParent: true, prTemplatePath: ".github/PULL_REQUEST_TEMPLATE/parent.md" });
  expect(sent[0]?.prBody).toBe(generation ? undefined : "Parent template");
});

it("hides fork templates while parent templates are loading", async () => {
  let release: ((choices: PrTemplateChoice[]) => void) | undefined;
  const load = vi.fn(({ targetParent }: { targetParent?: boolean }) => targetParent
    ? new Promise<PrTemplateChoice[]>((resolve) => { release = resolve; })
    : Promise.resolve([{ path: ".github/fork.md", body: "Fork" }]));
  function Example() {
    const [targetParent, setTargetParent] = useState(false);
    return <><button onClick={() => setTargetParent(true)}>Choose parent</button>
      <PrTemplatePicker base="main" targetParent={targetParent} cwd="/repo" threadId="t1" load={load} value="" onChange={() => {}} />
    </>;
  }
  const el = document.createElement("div"); document.body.append(el); const root = createRoot(el);
  cleanup = () => { release?.([]); root.unmount(); el.remove(); };
  root.render(<V1Boundary><Example /></V1Boundary>);
  await expect.element(page.getByRole("option", { name: ".github/fork.md" })).toBeInTheDocument();
  await page.getByRole("button", { name: "Choose parent" }).click();
  expect(document.querySelector('option[value=".github/fork.md"]')).toBeNull();
  await expect.poll(() => !!release).toBe(true);
  release?.([{ path: ".github/parent.md", body: "Parent" }]);
  await expect.element(page.getByRole("option", { name: ".github/parent.md" })).toBeInTheDocument();
});
