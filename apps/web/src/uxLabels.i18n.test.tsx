// @vitest-environment jsdom
import { act, createElement, createRef, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { ThreadId } from "@goat2/contracts";
import ko from "./i18n/translations/ko.ts";
import { setWebLocaleForTest } from "./i18n/index.ts";
import { SidebarThreadHeader } from "./components/sidebar/SidebarThreadHeader";
import { SidebarPriorityHeader } from "./components/sidebar/SidebarPriorityHeader";
import { ComposerPrimaryActions } from "./components/chat/ComposerPrimaryActions";
import { backgroundWorkBannerItem } from "./components/chat/ThreadActivityBanners";
import { V1I18n } from "./i18n";
import { formatSnoozePresetLabel } from "./generalSnoozePrefs";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let root: Root;
let element: HTMLDivElement;
function mount(node: ReactElement) {
  element = document.createElement("div"); document.body.append(element);
  root = createRoot(element); act(() => root.render(<V1I18n>{node}</V1I18n>)); return element;
}
beforeEach(() => setWebLocaleForTest("ko"));
afterEach(() => { if (root) act(() => root.unmount()); element?.remove(); setWebLocaleForTest(null); });

it("shows Korean snooze previews", () => {
  const format = formatSnoozePresetLabel("ko");
  function Preview() { return <div>{format({kind:"at", day:"today", time:"19:00"}, 0, "This evening")} / {format({kind:"at", day:"tomorrow", time:"09:00"}, 1, "Tomorrow")} / {format({kind:"at", day:"monday", time:"09:00"}, 7, "Next week")}</div>; }
  expect(mount(<Preview />).textContent).toBe(`${ko["ux.snooze.evening"]} / ${ko["settings.general.snooze.when.tomorrow"]} / ${ko["ux.snooze.nextWeek"]}`);
});

it("shows Korean new chat and priority with accessible names", () => {
  const view = mount(<><SidebarThreadHeader hasProjects={false} projectScope={null} onNewThread={() => {}} newThreadDisabled={false} newThreadShortcutLabel={null} newThreadInProjectShortcutLabel={null} showNewThreadInProjectHint={false} searchInputRef={createRef()} searchQuery="" onSearchQueryChange={() => {}} onSearchKeyDown={() => {}} isSearching={false} searchResultCount={0} activeSearchResultIndex={0} onClearSearch={() => {}} /><SidebarPriorityHeader count={2} canMarkAllRead={false} onMarkAllRead={() => {}} canClearRead={false} onClearRead={() => {}} /></>);
  expect(view.querySelector('[data-sidebar-new-chat]')?.textContent).toContain(ko["ux.sidebar.newChat"]);
  expect(view.querySelector('[data-sidebar-new-chat]')?.getAttribute('aria-label')).toBe(ko["ux.sidebar.newChat"]);
  const search = view.querySelector<HTMLInputElement>('input[type=search]');
  expect(search?.placeholder).toBe(ko["sidebar.search.placeholder"]);
  expect(search?.getAttribute("aria-label")).toBe(ko["sidebar.search.inputAria"]);
  expect(view.textContent).toContain(ko["ux.sidebar.priority"].replace('{count}', '2'));
  // MUX-2: the Priority header holds Sort/Filter [⫶] (and clear-read when there is read work); v1's … menu is gone.
  expect(view.querySelector(`button[aria-label="${ko["ux.sidebar.priorityActions"]}"]`)).toBeNull();
  expect(view.querySelector('[data-priority-header-actions] [data-sidebar-organize-trigger]')?.getAttribute('aria-label')).toBe(ko["sidebar.organize.triggerAria"]);
});

it("shows Korean decision submission and next states", () => {
 const props = {compact:false, canOperateThread:true, pendingAction:{questionIndex:0,isLastQuestion:true,canAdvance:true,isResponding:false,isComplete:true},isRunning:false,canInterrupt:false,showPlanFollowUpPrompt:false,promptHasText:false,isSendBusy:false,sendDisabledReason:null,isConnecting:false,isEnvironmentUnavailable:false,isPreparingWorktree:false,hasSendableContent:false,onPreviousPendingQuestion:()=>{},onInterrupt:()=>{},onImplementPlanInNewThread:()=>{}};
 const view=mount(createElement(ComposerPrimaryActions,props));
 expect(view.querySelector('button[type=submit]')?.textContent).toBe(ko['ux.decision.submitAnswer']);
 act(()=>root.render(<V1I18n>{createElement(ComposerPrimaryActions,{...props,pendingAction:{...props.pendingAction,isLastQuestion:false}})}</V1I18n>));
 expect(view.querySelector('button[type=submit]')?.textContent).toBe(ko['ux.decision.nextQuestion']);
 act(()=>root.render(<V1I18n>{createElement(ComposerPrimaryActions,{...props,pendingAction:{...props.pendingAction,isResponding:true}})}</V1I18n>));
 expect(view.querySelector('button[type=submit]')?.textContent).toBe(ko['ux.decision.submitting']);
});

it("shows Korean background work actions and accessible name", () => {
 const item=backgroundWorkBannerItem({threadId:ThreadId.make('t'),tasks:[{taskId:'a',kind:'subagent',description:'worker',childThreadId:ThreadId.make('c'),startedAt:'2026-12-03T10:00:00.000Z'}],stopDisabled:false,stopping:false,onStop:async()=>{},onOpenThread:()=>{}})!;
 const view=mount(<>{item.description}{item.actions}</>);
 expect(view.textContent).toContain(ko['ux.background.show']);
 expect(view.textContent).toContain(ko['ux.background.stop']);
 expect(view.querySelector('button[aria-label]')?.getAttribute('aria-label')).toBe(ko['ux.background.showSubagent'].replace('{label}','worker'));
});

// Wave 6 PR-050: send, stop, plan and compact controls speak the app's language.
it("shows Korean send, stop, plan and compact labels", () => {
 const base = {compact:false, canOperateThread:true, pendingAction:null, isRunning:false, canInterrupt:false, showPlanFollowUpPrompt:false, promptHasText:false, isSendBusy:false, sendDisabledReason:null, isConnecting:false, isEnvironmentUnavailable:false, isPreparingWorktree:false, hasSendableContent:true, onPreviousPendingQuestion:()=>{}, onInterrupt:()=>{}, onImplementPlanInNewThread:()=>{}};
 const view = mount(createElement(ComposerPrimaryActions, {...base, compactBeforeSendTokens: 120000}));
 expect(view.querySelector('button[type=submit]')?.getAttribute('aria-label')).toBe("압축하고 보내기");
 expect(view.querySelector('[data-chat-composer-compact-send] button[aria-pressed]')?.getAttribute('aria-label')).toMatch(/^보내기 전에 기록 .+토큰을 압축$/);
 act(()=>root.render(<V1I18n>{createElement(ComposerPrimaryActions,{...base})}</V1I18n>));
 expect(view.querySelector('button[type=submit]')?.getAttribute('aria-label')).toBe("메시지 보내기");
 act(()=>root.render(<V1I18n>{createElement(ComposerPrimaryActions,{...base, isRunning:true, canInterrupt:true, hasSendableContent:false, runId:"run-1"})}</V1I18n>));
 expect(view.querySelector('button[aria-label="생성 중지"]')).not.toBeNull();
 act(()=>root.render(<V1I18n>{createElement(ComposerPrimaryActions,{...base, showPlanFollowUpPrompt:true, hasSendableContent:false})}</V1I18n>));
 expect(view.querySelector('[data-chat-composer-implement-actions] button[type=submit]')?.textContent).toBe("구현");
 expect(view.querySelector('button[aria-label="구현 작업"]')).not.toBeNull();
});
