// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index";
import ko from "../../../../i18n/translations/ko.json";
import { LinkPullRequestDialogHost, openLinkPullRequestDialog } from "../../components/pullRequest/LinkPullRequestDialog";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { V1Boundary } from "../../V1Boundary";
import { installForgePort } from "./forgePort";
import { createTestForgePort } from "./forgeUi.fixtures";
import { V1GitActionsControl } from "./V1GitActionsControl";
import { V1PullRequestsSurface } from "./V1PullRequestsSurface";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const catalog: Record<string, string> = ko;
let root: Root;
let view: HTMLDivElement;
beforeEach(async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  installForgePort(createTestForgePort({ enabled: true }));
  if (typeof window.matchMedia !== "function") Object.defineProperty(window, "matchMedia", { configurable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }) });
  view = document.createElement("div"); document.body.appendChild(view); root = createRoot(view);
});
afterEach(() => {
  act(() => root.unmount()); view.remove(); installForgePort(null); setWebLocaleForTest(null);
});
async function mount(node: React.ReactNode) { await act(async () => { root.render(<V1Boundary>{node}</V1Boundary>); await Promise.resolve(); await Promise.resolve(); }); }
describe("forge surfaces in Korean", () => {
  it("translates the linked pull request list", async () => {
    await mount(<V1PullRequestsSurface threadId="t1" cwd="/repo" visible onSelectPullRequest={() => {}} />);
    expect(view.querySelector("h3")?.textContent).toBe(catalog["nav.pullRequests"]);
  });
  it("translates the pull request detail navigation", async () => {
    await mount(<V1PullRequestDetailSurface threadId="t1" cwd="/repo" reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }} detailTab="summary" visible onChangeDetailTab={() => {}} onBackToList={() => {}} />);
    expect(view.querySelector("button")?.getAttribute("aria-label")).toBe(catalog["pullRequest.backToList"]);
  });
  it("translates the link pull request dialog", async () => {
    await act(async () => { openLinkPullRequestDialog(scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t1"))); });
    await mount(<LinkPullRequestDialogHost />);
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(catalog["pullRequest.linkTitle"]);
    const cancel = [...document.querySelectorAll("button")].find((button) => button.textContent === catalog["settings.archived.cancel"]);
    await act(async () => { cancel?.click(); });
  });
  it("translates Git actions", async () => {
    await mount(<V1GitActionsControl threadId="t1" gitCwd="/repo" displayMode="panel" />);
    expect(view.querySelector("[data-git-actions-control]")?.getAttribute("aria-label")).toBe(catalog["forge.actions"]);
    expect(view.querySelector("[data-git-actions-control]")?.textContent).toContain(catalog["forge.commitPushKind"].replace("{kind}", "PR"));
  });
});
