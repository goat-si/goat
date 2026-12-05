// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index";
import koJson from "../../../../i18n/translations/ko.json";
import { ProjectFilePicker } from "../../components/files/ProjectFilePicker";
import { ProjectContentSearchDialog } from "../../components/search/ProjectContentSearchDialog";
import { ChangesFilterToolbar } from "../changes/V1ChangesSurface";
import { PullRequestChecksList } from "./pullRequestPresentation";
import { InitializeGitRow } from "./V1GitActionControlsParts";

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
});
