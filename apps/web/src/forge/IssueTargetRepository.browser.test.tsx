// A new issue goes to the repository it was written for, and to no other one, whatever happens to the list meanwhile.
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { V1Boundary } from "../V1Boundary.tsx";
import { NewIssueButton, type IssueInput, type IssueRepository, type IssueResult, type IssueTarget } from "./IssueWriteControls.tsx";

const repo = (name: string): IssueRepository => ({ title: name, cwd: "/" + name, host: "github.com", repository: "acme/" + name });
const OPEN = repo("open"), PRIVATE = repo("private"), THIRD = repo("third");

let end = () => {};
afterEach(() => { end(); localStorage.clear(); });

function mount(answer?: (target: IssueTarget, input: IssueInput) => Promise<IssueResult> | undefined) {
  const execute = vi.fn(async (target: IssueTarget, input: IssueInput): Promise<IssueResult> => {
    const own = answer?.(target, input);
    if (own) return own;
    if (input.kind === "capabilities") return { kind: "capabilities", accountId: "for " + target.repository, create: true, comment: true, update: true, close: true, reopen: true, metadata: true };
    if (input.kind === "candidates") return { kind: "candidates", labels: ["label of " + target.repository], assignees: [], truncated: false };
    return { kind: "created", number: 8, url: "https://github.com/" + target.repository + "/issues/8" };
  });
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  end = () => { root.unmount(); container.remove(); };
  return {
    execute,
    show: (repositories: readonly IssueRepository[], online = true) => root.render(<V1Boundary><NewIssueButton repositories={repositories} execute={execute} online={online} /></V1Boundary>),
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

it("waits for the remembered repository when it is missing on opening, and goes on when it is back", async () => {
  const form = mount();
  await writeForPrivate(form);
  await page.getByRole("button", { name: "Cancel" }).click();
  form.show([OPEN, THIRD]);
  await openForm();
  await expect.element(title).toHaveValue("Secret plan");
  await expect.element(create).toBeDisabled();
  await expect.element(select).toHaveDisplayValue(/acme\/private/);
  await expect.element(page.getByRole("status")).toHaveTextContent("not available");
  await expect.element(label("open")).not.toBeInTheDocument();
  form.show([THIRD, OPEN, PRIVATE]);
  await expect.element(create).toBeEnabled();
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

it("keeps the repository and its ticked labels when the list changes its order under the open form", async () => {
  const form = mount();
  await writeForPrivate(form);
  await label("private").click();
  form.show([PRIVATE, OPEN, THIRD]);
  await expect.element(select).toHaveDisplayValue(/acme\/private/);
  await expect.element(create).toBeEnabled();
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining({ ...forPrivate, labels: ["label of acme/private"] })]);
});

it("keeps the repository while the list is empty for a moment over a reconnect", async () => {
  const form = mount();
  await writeForPrivate(form);
  await label("private").click();
  form.show([], false);
  await expect.element(create).toBeDisabled();
  await expect.element(title).toHaveValue("Secret plan");
  form.show([OPEN], true);
  await expect.element(create).toBeDisabled();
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

it("never uses a late account or label answer of the repository chosen before", async () => {
  const late: Array<() => void> = [];
  const form = mount((target, input) => target.repository === "acme/open" && input.kind === "capabilities"
    ? new Promise((resolve) => late.push(() => resolve({ kind: "capabilities", accountId: "for acme/open", create: true, comment: true, update: true, close: true, reopen: true, metadata: true })))
    : undefined);
  await writeForPrivate(form);
  for (const answer of late) answer();
  await expect.element(label("private")).toBeVisible();
  await expect.element(label("open")).not.toBeInTheDocument();
  await create.click();
  await expect.poll(form.created).toEqual([expect.objectContaining(forPrivate)]);
});

it("starts a new issue with the first repository", async () => {
  const form = mount();
  form.show([OPEN, PRIVATE]);
  await openForm();
  await expect.element(select).toHaveDisplayValue(/acme\/open/);
});
