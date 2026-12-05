// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest, type WebLocale } from "../../../../i18n/index";
import koJson from "../../../../i18n/translations/ko.json";
import { ProjectFilePicker } from "../../components/files/ProjectFilePicker";
import { ProjectContentSearchDialog } from "../../components/search/ProjectContentSearchDialog";
import { ChangesFilterToolbar } from "../changes/V1ChangesSurface";
import { PullRequestChecksList } from "./pullRequestPresentation";
import { InitializeGitRow } from "./V1GitActionControlsParts";
import { PrMergeBox } from "./V1PullRequestActions";
import { createTestForgePort, PR_DETAIL, PR_OPEN } from "./forgeUi.fixtures";
import { PullRequestPeopleGhost } from "../../components/pullRequest/PullRequestGhosts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const ko: Record<string, string> = koJson;
let root: Root;
let view: HTMLDivElement;
beforeEach(async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  view = document.createElement("div");
  document.body.appendChild(view);
  root = createRoot(view);
});
afterEach(() => {
  act(() => root.unmount());
  view.remove();
  setWebLocaleForTest(null);
});
function mount(element: React.ReactNode) { act(() => root.render(element)); }
describe("right panel translations", () => {
  it("translates the file finder", () => {
    mount(<ProjectFilePicker setOpen={() => {}} />);
    expect(view.querySelector("input")?.getAttribute("aria-label")).toBe(ko["files.searchFiles"]);
  });
  it("translates the content finder", () => {
    mount(<ProjectContentSearchDialog setOpen={() => {}} />);
    expect(view.querySelector("input")?.getAttribute("aria-label")).toBe(ko["search.workspaceContents"]);
  });
  it("translates the changes filter", () => {
    mount(<ChangesFilterToolbar threadId="test-i18n" files={[{ path: "a.ts", previousPath: null, changeType: "change", additions: 1, deletions: 0 }]} onSelectFile={() => {}} />);
    expect(view.querySelector("input")?.getAttribute("aria-label")).toBe(ko["changes.findFiles"]);
  });
  it("translates empty pull request checks", () => {
    mount(<PullRequestChecksList checks={[]} />);
    expect(view.textContent).toBe(ko["pullRequest.noChecks"]);
  });
  it("translates Git initialization", () => {
    mount(<InitializeGitRow run={async () => {}} disabled={false} />);
    expect(view.querySelector("button")?.textContent).toBe(ko["forge.initializeGit"]);
  });
  it("translates the people loading status", () => {
    mount(<PullRequestPeopleGhost />);
    expect(view.querySelector('[role="status"]')?.getAttribute("aria-label")).toBe("사용자를 불러오는 중");
  });
  it.each([
    ["de", "Personen werden geladen"], ["es", "Cargando personas"],
    ["fr", "Chargement des personnes"], ["ja", "ユーザーを読み込み中"],
    ["ko", "사용자를 불러오는 중"], ["pt-BR", "Carregando pessoas"],
    ["ru", "Загрузка пользователей"], ["zh", "正在加载人员"],
  ] as Array<[WebLocale, string]>)("uses the %s catalog for PR people loading", async (locale, expected) => {
    await loadWebLocale(locale);
    act(() => setWebLocaleForTest(locale));
    mount(<PullRequestPeopleGhost />);
    expect(view.querySelector('[role="status"]')?.getAttribute("aria-label")).toBe(expected);
  });
  it("translates the primary auto-merge action and method", () => {
    const state = { permissions: { autoMergeEnabled: false, capabilities: { actions: ["merge", "enable-auto-merge"], mergeMethods: ["squash"] }, viewerPermissions: { actions: ["merge", "enable-auto-merge"] } }, pending: false, ownerUnavailable: null } as unknown as Parameters<typeof PrMergeBox>[0]["state"];
    const detail = { ...PR_DETAIL, summary: { ...PR_OPEN, checksState: "pending" }, mergeCapabilities: { merge: false, squash: true, rebase: false } };
    mount(<PrMergeBox detail={detail} state={state} port={{ ...createTestForgePort({ enabled: true }), supportsPrMethod: () => true }} selected="squash" setSelected={() => {}} />);
    expect(view.querySelector('select')?.getAttribute("aria-label")).toBe("병합 방식");
    expect(view.querySelector('button')?.getAttribute("aria-label")).toBe("자동 병합 (스쿼시 후 병합)");
  });
});
