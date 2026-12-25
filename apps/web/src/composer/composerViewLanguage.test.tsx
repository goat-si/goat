// @vitest-environment jsdom
// The composer's menus, model picker, branch picker, notices, attachments and voice errors kept GOAT 1's English in every
// language. Each part is rendered in English and then in Korean, so the English stays as it was and a change of language
// shows at once.
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ProviderWait } from "@goat2/contracts-rs";
import { __setClientSettingsForTests, getClientSettings } from "../hooks/useSettings";
import { loadWebLocale, setWebLocaleForTest, webT } from "../i18n/index.ts";
import ko from "../i18n/translations/ko.ts";
import { attachmentUploadForEnvironment } from "../lib/attachmentUploadState";
import { transferErrorText } from "../lib/attachmentUploadQueue";
import { changeRequestNoun } from "../components/BranchToolbar.logic";
import { BranchPicker } from "../components/BranchPicker";
import { BranchToolbarEnvironmentSelector } from "../components/BranchToolbarEnvironmentSelector";
import { ProjectEnvironmentBadge } from "../components/ProjectEnvironmentBadge";
import { ComposerBannerStack } from "../components/chat/ComposerBannerStack";
import { ComposerFooterModeControls } from "../components/chat/ComposerFooterControls";
import { ModelListRow } from "../components/chat/ModelListRow";
import { ModelPickerProviderNotices } from "../components/chat/ModelPickerProviderNotices";
import { ModelPickerSidebar } from "../components/chat/ModelPickerSidebar";
import { ProviderModelPicker } from "../components/chat/ProviderModelPicker";
import { TraitsPicker } from "../components/chat/TraitsPicker";
import { Combobox, ComboboxTrigger } from "../components/ui/combobox";
import { V1Boundary } from "../V1Boundary";
import { saveLiveVoiceProviderKey } from "../voice/liveVoiceByokApi.ts";
import { ComposerPrimaryActionButton } from "./ComposerPrimaryActionButton.tsx";
import { createLargePasteChip } from "./largePaste.ts";
import { stashEntrySnippet, type PromptStashEntry } from "./promptStashStore.ts";
import { presentProviderWait } from "./providerWait.ts";
import { deriveComposerUsageThreshold } from "./usageThreshold.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLDivElement;

beforeEach(async () => {
  Object.defineProperty(window, "matchMedia", { configurable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }) });
  globalThis.ResizeObserver ??= class { observe() {} unobserve() {} disconnect() {} } as never;
  // jsdom lays nothing out, so a range has no size to compare.
  Range.prototype.getBoundingClientRect ??= () => new DOMRect();
  await loadWebLocale("ko");
  setWebLocaleForTest("en");
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.unstubAllGlobals();
});

const render = (node: ReactNode) => act(async () => root.render(<V1Boundary>{node}</V1Boundary>));
const korean = () => act(async () => setWebLocaleForTest("ko"));
/** Every text and accessible name on the page, popups included (without the word joiner Base UI adds to a live region). */
const words = () => {
  const out: string[] = [];
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  while (walk.nextNode()) out.push(walk.currentNode.textContent ?? "");
  for (const element of document.body.querySelectorAll("[aria-label],[placeholder]")) {
    out.push(element.getAttribute("aria-label") ?? "", element.getAttribute("placeholder") ?? "");
  }
  return out.map((text) => text.replaceAll("\u2060", ""));
};
/** The page says each English text now, and its Korean one (and none of the English) after the language changes. */
async function follows(node: ReactNode, pairs: ReadonlyArray<readonly [english: string, korean: string]>, open?: () => unknown) {
  await render(node);
  if (open) await act(async () => { await open(); });
  const english = words();
  for (const [text] of pairs) expect(english).toContain(text);
  await korean();
  const translated = words();
  for (const [text, expected] of pairs) {
    expect(translated).toContain(expected);
    expect(translated).not.toContain(text);
  }
}
const noop = () => {};
const provider = (instanceId: string, over: object = {}) => ({
  instanceId, driverKind: instanceId, displayName: "Codex", enabled: true, status: "ready", isAvailable: true, installed: true,
  models: [], snapshot: { instanceId, driver: instanceId, auth: { status: "unauthenticated" }, message: "Sign in first" }, ...over,
}) as never;

it("the branch picker's search, empty list and remote switch", () =>
  follows(
    <BranchPicker
      items={[]} filteredItems={[]} open onOpenChange={noop} onSelectItem={noop} value={null} query="" resultsQuery="" onQueryChange={noop}
      hasNextPage={false} isFetchingNextPage={false} onLoadNext={noop} statusText={null}
      originControl={{ checked: false, onCheckedChange: noop }} popupProps={{}} renderItem={() => null}
    >
      <ComboboxTrigger>main</ComboboxTrigger>
    </BranchPicker>,
    [["Search refs...", "참조 검색..."], ["No refs found.", "참조를 찾지 못했어요."], ["Start from remote", "원격 브랜치에서 시작"], ["Start worktree from remote", "원격 브랜치에서 워크트리 시작"]],
  ));

it("the machine menu", () =>
  follows(
    <BranchToolbarEnvironmentSelector envLocked={false} environmentId={"a" as never} availableEnvironments={[]} onEnvironmentChange={noop} onAddToMachine={noop} onAutoEnvironment={noop} />,
    [["Run on", ko["newThread.runOn"]], ["Auto balance", ko["thread.runContext.autoBalance"]], ["Add to another machine", ko["thread.runContext.addToAnotherMachine"]]],
    () => host.querySelector<HTMLElement>("[data-composer-shortcut]")!.click(),
  ));

it("the machines a project is also on", () =>
  follows(
    <ProjectEnvironmentBadge
      group={{ memberProjects: [{ environmentId: "here" }, { environmentId: "a", environmentLabel: "Studio" }, { environmentId: "b" }] } as never}
      primaryEnvironmentId={"here" as never} machineByEnvironmentId={new Map()}
    />,
    [["Also on Remote, Studio", "Studio, 원격에도 있음"]],
  ));

it("notices behind the front one, and their dismissal", () =>
  follows(
    <ComposerBannerStack items={[
      { id: "a", variant: "warning", icon: null, title: "A", onDismiss: noop },
      { id: "b", variant: "default", icon: null, title: "B" },
    ]} />,
    [["Show other notices", "다른 알림 보기"], ["Other notices", "다른 알림"], ["Dismiss warning", "경고 닫기"]],
  ));

it("the plan and build switch", () =>
  follows(
    <ComposerFooterModeControls showInteractionModeToggle interactionMode={"plan" as never} runtimeMode="full-access" runtimeModeOptions={[]} onToggleInteractionMode={noop} onRuntimeModeChange={noop} />,
    [["Plan", "계획"], ["Plan mode. Click to return to normal build mode", "계획 모드예요. 클릭하면 일반 구현 모드로 돌아가요"]],
  ));

it("the primary button's own names", async () => {
  await follows(<ComposerPrimaryActionButton mode="live" />, [["Start Live Voice", "라이브 음성 시작"]]);
  setWebLocaleForTest("en");
  await follows(<ComposerPrimaryActionButton mode="send" />, [["Send", ko["composer.send.label"]]]);
});

it("a model row", () =>
  follows(
    <Combobox inline open items={["x"]} filter={null}>
      <ModelListRow index={0} slug="gpt" name="GPT" instanceId={"codex" as never} driverKind={"codex" as never} providerDisplayName="Codex" isFavorite={false} isSelected={false} showProvider={false} showNewBadge unavailable onToggleFavorite={noop} />
    </Combobox>,
    [["New model", ko["composerView.newModel"]], ["New", "신규"], ["Unavailable", ko["providers.state.unavailable"]], ["Add to favorites", "즐겨찾기에 추가"]],
  ));

it("the model picker's provider rail, with the provider's own message kept", () =>
  follows(
    <ModelPickerSidebar
      selectedInstanceId="favorites" onSelectInstance={noop} onFocusSearch={noop} onAddProvider={noop}
      newBadgeInstanceIds={new Set(["ok"]) as never}
      instanceEntries={[provider("ok"), provider("off", { enabled: false }), provider("bad", { status: "error" }), provider("slow", { status: "warning", snapshot: { auth: { status: "unknown" } } })]}
    />,
    [
      ["Providers", ko["usage.sidebar.providersSection"]], ["Favorites", ko["providers.modelChip.favorites"]], ["Add provider", "프로바이더 추가"],
      ["Codex, new", "Codex, 신규"], ["Codex: Disabled in settings.", "Codex: 설정에서 꺼져 있어요."],
      ["Codex: Unavailable. Sign in first", "Codex: 사용할 수 없어요. Sign in first"], ["Codex: Limited.", "Codex: 일부 기능만 쓸 수 있어요."],
    ],
  ));

it("the model picker's setup and update notices", () =>
  follows(
    <Combobox inline open items={[]}>
      <ModelPickerProviderNotices setupEntries={[provider("a")]} emptyLabel="" updateRequiredNotices={[{ instanceId: "a" as never, notice: "Update Codex", canUpdateInSettings: true }]} onRequestClose={noop} onOpenProviderSetup={noop} />
    </Combobox>,
    [["Open provider setup", "프로바이더 설정 열기"], ["Provider settings", "프로바이더 설정"]],
  ));

it("the model picker's trigger", async () => {
  const picker = (models: ReadonlyArray<string>) => (
    <ProviderModelPicker environmentId={null} activeInstanceId={"codex" as never} model="a" lockedProvider={null} instanceEntries={[]} modelOptionsByInstance={new Map()} onInstanceModelChange={noop}
      selectedModels={models.map((model) => ({ instanceId: "codex" as never, model }))} />
  );
  await follows(picker([]), [["Choose models", "모델 선택"]]);
  setWebLocaleForTest("en");
  await follows(picker(["a", "b", "c", "d"]), [["a, b, 2 more", "a, b 외 2개"]]);
});

it("the open model picker", () =>
  follows(
    <ProviderModelPicker environmentId={null} activeInstanceId={"codex" as never} model="a" lockedProvider={null} open instanceEntries={[provider("codex")]}
      modelOptionsByInstance={new Map([["codex" as never, []]])} onInstanceModelChange={noop} />,
    [["Search models...", "모델 검색..."], ["No models found", "모델을 찾지 못했어요"]],
    () => import("../components/chat/ModelPickerContent"),
  ));

it("a saved model's options and the reasoning control", () =>
  follows(
    <TraitsPicker provider={"codex" as never} instanceId={"codex" as never} models={[]} model="gone" isComposerOwned planModeEnabled onModelOptionsChange={noop} onOpenModelPicker={noop}
      modelOptions={[{ id: "reasoningEffort", value: "high" }, { id: "agent", value: "reviewer" }]} />,
    [["Reasoning", "추론"], ["Reasoning effort", ko["modelChip.effort.reasoning"]], ["Agent", ko["agents.fallbackName"]], ["Change model, current gone", "모델 변경, 현재 gone"]],
    () => host.querySelector<HTMLElement>("[data-chat-composer-traits-trigger]")!.click(),
  ));

it("texts made outside a component", async () => {
  const usage = { state: "value", stale: false, exhausted: false, remainingPercent: 10, label: "Codex", resetsAt: "2026-12-24T13:07:42.000Z" } as never;
  const wait = { state: "silent", runId: "r", since: "2026-12-24T13:07:42.000Z" } as ProviderWait;
  const entry = { id: "s", createdAt: "", prompt: "", largePastes: [createLargePasteChip("a\nb"), createLargePasteChip("c\nd")] } as PromptStashEntry;
  const cancelled = () => attachmentUploadForEnvironment({ status: "ready", environmentId: "a" as never, attachmentId: "x" }, "b" as never);
  const resets = (locale: string, hour12?: boolean) => new Date("2026-12-24T13:07:42.000Z").toLocaleString(locale, hour12 === undefined ? {} : { hour12 });

  expect(changeRequestNoun("merge request", webT)).toBe("merge request");
  expect(stashEntrySnippet(entry)).toBe("(2 pasted text blocks)");
  expect(stashEntrySnippet({ ...entry, largePastes: [] })).toBe("(empty)");
  expect(cancelled()).toMatchObject({ reason: "Upload cancelled" });
  expect(["Upload failed", "Upload timed out", "Upload rejected (413)"].map(transferErrorText)).toEqual(["Upload failed", "Upload timed out", "Upload rejected (413)"]);
  await expect(saveLiveVoiceProviderKey("openai" as never, "k", async () => new Response("{}", { status: 500 }))).rejects.toThrow(/^(Host is offline|Failed to save API key \(500\))$/);

  setWebLocaleForTest("ko");
  expect(changeRequestNoun("merge request", webT)).toBe(ko["forge.mrSingular"]);
  expect(stashEntrySnippet(entry)).toBe("(붙여넣은 텍스트 2개)");
  expect(stashEntrySnippet({ ...entry, largePastes: [] })).toBe("(비어 있음)");
  expect(cancelled()).toMatchObject({ reason: "업로드를 취소했어요" });
  expect(["Upload failed", "Upload timed out", "Upload rejected (413)", "disk full"].map(transferErrorText)).toEqual([ko["composer.uploadFailed"], "업로드 시간이 초과됐어요", "업로드가 거부됐어요 (413)", "disk full"]);
  await expect(saveLiveVoiceProviderKey("openai" as never, "k", async () => new Response("{}", { status: 500 }))).rejects.toThrow(/^(호스트가 오프라인이에요|API 키를 저장하지 못했어요 \(500\))$/);
  expect(deriveComposerUsageThreshold(usage, "ko")?.detail).toContain(resets("ko"));
  expect(presentProviderWait(wait, undefined, undefined, "ko")?.detail).toContain("오후");

  // The time format setting decides the clock, as it does for every other time in the app.
  const settings = __setClientSettingsForTests({ ...getClientSettings(), timestampFormat: "24-hour" });
  try {
    expect(deriveComposerUsageThreshold(usage, "ko")?.detail).toContain(resets("ko", false));
  } finally {
    settings[Symbol.dispose]();
  }
});
