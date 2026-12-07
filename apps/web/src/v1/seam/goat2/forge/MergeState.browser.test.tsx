import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import { V1Boundary } from "../../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort, PR_DETAIL, PR_OPEN } from "./forgeUi.fixtures.ts";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";

let root: Root | undefined;
let mount: HTMLDivElement | undefined;
afterEach(() => { root?.unmount(); mount?.remove(); root = undefined; mount = undefined; installForgePort(null); });

function show(fields: { mergeStateStatus?: string; behindBy?: number }) {
  const detail = { ...PR_DETAIL, ...fields };
  installForgePort(createTestForgePort({ enabled: true, detail }));
  mount = document.createElement("div");
  document.body.append(mount);
  root = createRoot(mount);
  root.render(<V1Boundary><V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={PR_OPEN} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} /></V1Boundary>);
}

it.each([
  ["CLEAN", "Merge state: clean"],
  ["BEHIND", "Branch is behind goat2"],
  ["DIRTY", "Branch has conflicts"],
  ["BLOCKED", "Required reviews or checks have not been satisfied"],
  ["UNSTABLE", "Some non-required checks failed"],
  ["DRAFT", "Pull request is a draft"],
  ["HAS_HOOKS", "Merge requires hooks"],
])("shows the %s merge state", async (mergeStateStatus, label) => {
  show({ mergeStateStatus });
  await expect.element(page.getByText(label, { exact: true })).toBeVisible();
});

it("uses the singular behind count", async () => {
  show({ mergeStateStatus: "BEHIND", behindBy: 1 });
  await expect.element(page.getByText("1 commit behind goat2", { exact: true })).toBeVisible();
  expect(document.querySelector("[data-pr-merge-state]")?.textContent).toBe("1 commit behind goat2");
});

it("shows the behind count without assuming the merge state", async () => {
  show({ behindBy: 2 });
  await expect.element(page.getByText("2 commits behind goat2", { exact: true })).toBeVisible();
  expect(document.body.textContent).not.toContain("Merge state: clean");
});

it("does not invent a status for older hosts", async () => {
  show({});
  await expect.element(page.getByText(PR_OPEN.title)).toBeVisible();
  expect(document.querySelector("[data-pr-merge-state]")).toBeNull();
});
it.each(["UNKNOWN", "FUTURE_STATUS", "constructor"])("shows nothing new for unknown state %s", async (mergeStateStatus) => {
  show({ mergeStateStatus, behindBy: 0 });
  await expect.element(page.getByText(PR_OPEN.title)).toBeVisible();
  expect(document.querySelector("[data-pr-merge-state]")).toBeNull();
});
it("shows a positive count even when the merge state is unknown", async () => {
  show({ mergeStateStatus: "UNKNOWN", behindBy: 2 });
  await expect.element(page.getByText("2 commits behind goat2", { exact: true })).toBeVisible();
  expect(document.querySelector("[data-pr-merge-state]")?.textContent).toBe("2 commits behind goat2");
});

it.each([[1, "коммит"], [2, "коммита"], [5, "коммитов"], [21, "коммит"]] as const)("uses Russian plural form for %s commits", async (count, word) => {
  const { loadWebLocale, setWebLocaleForTest } = await import("../../../../i18n/index.ts");
  await loadWebLocale("ru"); setWebLocaleForTest("ru");
  try {
    show({ mergeStateStatus: "BEHIND", behindBy: count });
    await expect.element(page.getByText(`Отставание от goat2: ${count} ${word}`, { exact: true })).toBeVisible();
  } finally { setWebLocaleForTest(null); }
});
