// A new issue goes to the repository it was written for, and to no other one, whatever happens to the list meanwhile.
import type { ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { V1Boundary } from "../V1Boundary.tsx";
import { installForgePort, type ForgePort } from "./forgePort.ts";
import { createTestForgePort } from "./forgeUi.fixtures.ts";
import { NewIssueButton, type IssueInput, type IssueRepository, type IssueResult, type IssueTarget } from "./IssueWriteControls.tsx";
import { V1PullRequestsScreen } from "./V1PullRequestsScreen.tsx";

const repo = (name: string): IssueRepository => ({ title: name, cwd: "/" + name, host: "github.com", repository: "acme/" + name });
const OPEN = repo("open"), PRIVATE = repo("private"), THIRD = repo("third");
const capabilities = (repository: string): IssueResult => ({ kind: "capabilities", accountId: "for " + repository, create: true, comment: true, update: true, close: true, reopen: true, metadata: true });
const answer = (repository: string, input: IssueInput): IssueResult => input.kind === "capabilities" ? capabilities(repository)
  : input.kind === "candidates" ? { kind: "candidates", labels: ["label of " + repository], assignees: [], truncated: false }
  : { kind: "created", number: 8, url: "https://github.com/" + repository + "/issues/8" };

let end = () => {};
afterEach(() => { end(); installForgePort(null); localStorage.clear(); });

function mount(own?: (target: IssueTarget, input: IssueInput) => Promise<IssueResult> | undefined) {
  const execute = vi.fn(async (target: IssueTarget, input: IssueInput) => await own?.(target, input) ?? answer(target.repository, input));
  const container = document.createElement("div");
  container.style.cssText = "display:flex;width:1400px;height:800px";
  document.body.append(container);
  const root = createRoot(container);
  end = () => { root.unmount(); container.remove(); };
  const render = (node: ReactNode) => root.render(<V1Boundary style={{ display: "flex", flex: 1 }}>{node}</V1Boundary>);
  return {
    render,
    show: (repositories: readonly IssueRepository[], online = true) => render(<NewIssueButton repositories={repositories} execute={execute} online={online} />),
    inHost: () => {
      const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
      const host = (node: ReactNode) => render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{node}</HostProvider>);
      return { client, away: () => host(null), back: async () => { host(<NewIssueButton repositories={[PRIVATE]} execute={execute} />); await expect.element(page.getByRole("button", { name: "New issue" })).toBeVisible(); } };
    },
    created: () => execute.mock.calls.filter(([, input]) => input.kind === "create").map(([target, input]) => ({ repository: target.repository, cwd: target.cwd, account: target.expectedAccountId, ...input })),
  };
}
const openForm = () => page.getByRole("button", { name: "New issue" }).click();
const title = page.getByRole("textbox", { name: "Issue title" });
const select = page.getByRole("combobox", { name: "Repository" });
const create = page.getByRole("button", { name: "Create issue" });
const label = (name: string) => page.getByRole("checkbox", { name: "label of acme/" + name });
const forPrivate = { repository: "acme/private", cwd: "/private", account: "for acme/private", kind: "create", title: "Secret plan" };

async function writeForPrivate(form: ReturnType<typeof mount>) {
  form.show([OPEN, PRIVATE]);
  await openForm();
  await select.selectOptions("private · acme/private");
  await title.fill("Secret plan");
  await expect.element(create).toBeEnabled();
}

it("keeps the repository on the pull request screen when another project arrives before it", async () => {
  let arrive = () => {};
  const arrived = new Promise<void>((resolve) => { arrive = resolve; });
  const sent: Array<{ repository: string; cwd: string; input: IssueInput }> = [];
  installForgePort({
    ...createTestForgePort({ enabled: true }),
    isEnabled: () => true,
    listPullRequests: async ({ cwd }: { cwd: string }) => {
      await arrived;
      return { scopeId: cwd, host: "github.com", repository: "Acme" + cwd, items: [], truncated: false, continues: false };
    },
    supportsIssueWrite: () => true,
    issueWrite: async ({ cwd, issue, input }: { cwd: string; issue: { repository: string }; input: IssueInput }) => {
      sent.push({ repository: issue.repository, cwd, input });
      return answer(issue.repository, input);
    },
  } as unknown as ForgePort);
  const project = (name: string, more: object = {}) => ({ id: name, title: name, workspaceRoot: "/" + name, archivedAt: null, deletedAt: null, ...more });
  // Only the second project's repository is known before the lists arrive, in the spelling of its identity.
  const projects = [project("open"), project("private", { repositoryIdentity: { provider: "github", canonicalKey: "github.com/acme/private" } })];
  mount().render(<V1PullRequestsScreen projects={projects as never} projectsUnavailable={null} />);
  await openForm();
  await title.fill("Secret plan");
  await expect.element(select).toHaveDisplayValue(/acme\/private/i);
  arrive();
  await expect.poll(() => (select.element() as HTMLSelectElement).options.length).toBe(2);
  await expect.element(select).toHaveDisplayValue(/acme\/private/i);
  await create.click();
  await expect.poll(() => sent.filter(({ input }) => input.kind === "create").map(({ repository, cwd }) => [repository.toLowerCase(), cwd])).toEqual([["acme/private", "/private"]]);
});

it("keeps the repository and its ticked labels when the list changes its order under the open form", async () => {
  const form = mount();
  await writeForPrivate(form);
  await label("private").click();
  form.show([PRIVATE, OPEN, THIRD]);
  await expect.element(select).toHaveDisplayValue(/acme\/private/);
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining({ ...forPrivate, labels: ["label of acme/private"] })]);
});

it("creates nothing while the repository is missing from the list, and goes on when it is back", async () => {
  const form = mount();
  await writeForPrivate(form);
  form.show([]);
  await expect.element(create).toBeDisabled();
  form.show([OPEN, THIRD]);
  await expect.element(create).toBeDisabled();
  await expect.element(title).toHaveValue("Secret plan");
  await expect.element(select).toHaveDisplayValue(/acme\/private/);
  await expect.element(page.getByRole("status")).toHaveTextContent("This repository is not available right now. You can go on when it is back in the list, or choose another one.");
  form.show([THIRD, OPEN, PRIVATE]);
  await expect.element(create).toBeEnabled();
  await expect.element(page.getByRole("status")).not.toBeInTheDocument();
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining(forPrivate)]);
});

it("goes to another repository only when the person chooses it", async () => {
  const form = mount();
  await writeForPrivate(form);
  form.show([OPEN, THIRD]);
  await expect.element(create).toBeDisabled();
  await select.selectOptions("third · acme/third");
  await expect.element(create).toBeEnabled();
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining({ repository: "acme/third", cwd: "/third", account: "for acme/third", title: "Secret plan" })]);
});

it("opens again on the repository that the text still in the form was written for", async () => {
  const form = mount();
  await writeForPrivate(form);
  await page.getByRole("button", { name: "Cancel" }).click();
  await openForm();
  await expect.element(title).toHaveValue("Secret plan");
  await expect.element(create).toBeEnabled();
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining(forPrivate)]);
  await expect.element(title).not.toBeInTheDocument();
  await openForm();
  await expect.element(title).toHaveValue("");
  await expect.element(select).toHaveDisplayValue(/acme\/open/);
});

it("never uses a late account or label answer of the repository chosen before", async () => {
  const late: Array<() => void> = [];
  const form = mount((target, input) => target.repository === "acme/open" && input.kind === "capabilities"
    ? new Promise((resolve) => { late.push(() => resolve(capabilities("acme/open"))); })
    : undefined);
  await writeForPrivate(form);
  for (const now of late) now();
  await expect.element(label("private")).toBeVisible();
  await expect.element(label("open")).not.toBeInTheDocument();
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining(forPrivate)]);
});

it("takes a repository that only changed its letter case for the same one", async () => {
  const form = mount();
  await writeForPrivate(form);
  form.show([OPEN, { ...PRIVATE, title: "Private", host: "GitHub.com", repository: "Acme/Private" }]);
  await expect.element(select).toHaveDisplayValue("Private · Acme/Private");
  await expect.element(create).toBeEnabled();
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining({ ...forPrivate, repository: "Acme/Private" })]);
});

it("keeps the chosen folder of a repository that is open in two", async () => {
  const form = mount();
  const first = { ...PRIVATE, title: "first", cwd: "/first" }, second = { ...PRIVATE, title: "second", cwd: "/second" };
  form.show([first, second]);
  await openForm();
  await select.selectOptions("second · acme/private");
  await title.fill("Secret plan");
  form.show([second, first]);
  await expect.element(select).toHaveDisplayValue(/second/);
  await expect.element(create).toBeEnabled();
  form.show([first]);
  await expect.element(create).toBeDisabled();
  form.show([first, second]);
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining({ ...forPrivate, cwd: "/second" })]);
});

it("creates nothing when the chosen folder now belongs to another repository", async () => {
  const form = mount();
  await writeForPrivate(form);
  form.show([OPEN, { ...PRIVATE, repository: "acme/moved" }]);
  await expect.element(create).toBeDisabled();
  await expect.element(select).toHaveDisplayValue(/acme\/private/);
  expect(form.created()).toEqual([]);
});

it("ignores an account answer that arrives while the repository is missing, and asks again when it is back", async () => {
  let now: (() => void) | undefined;
  const form = mount((target, input) => target.repository === "acme/private" && input.kind === "capabilities" && !now
    ? new Promise((resolve) => { now = () => resolve(capabilities("acme/private")); })
    : undefined);
  form.show([OPEN, PRIVATE]);
  await openForm();
  await select.selectOptions("private · acme/private");
  await title.fill("Secret plan");
  form.show([OPEN, THIRD]);
  await expect.element(select).toHaveDisplayValue(/acme\/private/);
  now!();
  await expect.element(create).toBeDisabled();
  form.show([PRIVATE, OPEN, THIRD]);
  await expect.element(create).toBeEnabled();
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining(forPrivate)]);
});

it("waits for the repository of a kept text that is missing on opening, asks for its account when it is back, and goes on", async () => {
  const form = mount();
  await writeForPrivate(form);
  await page.getByRole("button", { name: "Cancel" }).click();
  form.show([OPEN, THIRD]);
  await openForm();
  await expect.element(title).toHaveValue("Secret plan");
  await expect.element(create).toBeDisabled();
  await expect.element(select).toHaveDisplayValue(/acme\/private/);
  await expect.element(label("open")).not.toBeInTheDocument();
  form.show([THIRD, OPEN, PRIVATE]);
  await expect.element(create).toBeEnabled();
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining(forPrivate)]);
});

it("keeps the repository and its ticked labels over a reconnect", async () => {
  const form = mount();
  await writeForPrivate(form);
  await label("private").click();
  form.show([], false);
  await expect.element(create).toBeDisabled();
  await expect.element(title).toHaveValue("Secret plan");
  form.show([THIRD, OPEN, PRIVATE], true);
  await expect.element(create).toBeEnabled();
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining({ ...forPrivate, labels: ["label of acme/private"] })]);
});

it("keeps a chosen repository also before anything is written", async () => {
  const form = mount();
  form.show([OPEN, PRIVATE]);
  await openForm();
  await select.selectOptions("private · acme/private");
  form.show([PRIVATE, OPEN]);
  await title.fill("Secret plan");
  await expect.element(create).toBeEnabled();
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining(forPrivate)]);
});

it("drops the text of a created issue also when the form was closed and opened again before the answer", async () => {
  let done = () => {};
  const form = mount((_target, input) => input.kind === "create" ? new Promise((resolve) => { done = () => resolve(answer("acme/private", input)); }) : undefined);
  const { client, away, back } = form.inHost();
  await back();
  await openForm();
  await title.fill("Secret plan");
  await create.click();
  away();
  await expect.element(title).not.toBeInTheDocument();
  await back();
  await openForm();
  await expect.element(title).toHaveValue("Secret plan");
  done();
  await expect.element(title).toHaveValue("");
  client.close();
});

it("asks for the account once more when the repository is back after a failed check, and not again and again", async () => {
  let asked = 0, works = false;
  const form = mount((target, input) => {
    if (target.repository !== "acme/private" || input.kind !== "capabilities") return undefined;
    asked += 1;
    return works ? undefined : Promise.reject(new Error("offline"));
  });
  form.show([OPEN, PRIVATE]);
  await openForm();
  await select.selectOptions("private · acme/private");
  await title.fill("Secret plan");
  await expect.element(page.getByRole("alert")).toBeVisible();
  expect(asked).toBe(1);
  await page.getByRole("button", { name: "Cancel" }).click();
  form.show([OPEN, THIRD]);
  await openForm();
  await expect.element(page.getByRole("status")).toBeVisible();
  form.show([OPEN, PRIVATE]);
  await expect.poll(() => asked).toBe(2);
  await expect.element(page.getByRole("alert")).toBeVisible();
  // Still failing: a list that is drawn again asks nothing.
  form.show([PRIVATE, OPEN]);
  form.show([PRIVATE, OPEN, THIRD]);
  await expect.poll(() => select.element().querySelectorAll("option").length).toBe(3);
  expect(asked).toBe(2);
  works = true;
  form.show([OPEN]);
  await expect.element(page.getByRole("status")).toBeVisible();
  form.show([OPEN, PRIVATE]);
  await expect.element(create).toBeEnabled();
  expect(asked).toBe(3);
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining(forPrivate)]);
});
