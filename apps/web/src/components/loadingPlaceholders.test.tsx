// @vitest-environment jsdom
// The loading placeholders speak once and in the person's language: a spinner inside a status was a second status, some
// names were English literals, and the diff placeholder carried its words twice.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest, webT } from "../i18n/index.ts";
import { WorkHistorySkeleton } from "./chat/WorkHistorySkeleton.tsx";
import { DeviceLoadingView } from "./device/DeviceLoadingView.tsx";
import { DiffPanelLoadingState } from "./DiffPanelShell.tsx";
import { DiffFileLoadingBoundary } from "./diffs/DiffFileLoadingBoundary.tsx";
import { FileSurfaceLoading } from "./files/fileSurfaceChrome.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
beforeAll(() => {
  globalThis.IntersectionObserver ??= class { observe() {} unobserve() {} disconnect() {} takeRecords() { return []; } } as never;
  return loadWebLocale("ko");
});
const cleanups: Array<() => void> = [];
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); setWebLocaleForTest(null); });

function mount(node: ReactNode): HTMLElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(node));
  cleanups.push(() => { act(() => root.unmount()); container.remove(); });
  return container;
}
/** What a screen reader finds: the statuses outside hidden decoration, each with its name or its words. */
const statuses = (view: HTMLElement) => [...view.querySelectorAll<HTMLElement>("[role=status]")]
  .filter((el) => !el.closest("[aria-hidden=true]"))
  .map((el) => [el.getAttribute("aria-label"), el.textContent].filter(Boolean).join(" | "));
const ko = (key: Parameters<typeof webT>[0]) => webT(key);

it("names each placeholder once, in the person's language", () => {
  act(() => setWebLocaleForTest("ko"));
  expect(statuses(mount(<WorkHistorySkeleton />))).toEqual([ko("thread.agentActivityLoading")]);
  expect(statuses(mount(<FileSurfaceLoading />))).toEqual([ko("popout.surface.loading.file")]);
  expect(statuses(mount(<DiffFileLoadingBoundary load={() => {}} count={3} />))).toEqual([ko("popout.surface.loading.diff")]);
  expect(statuses(mount(<DiffPanelLoadingState label="diff" />))).toEqual(["diff"]);
});

it("says the device, its version and the step in one status", () => {
  const view = mount(<DeviceLoadingView name="iPhone" description="iOS 27" stage="opening" message="Opening device…" />);
  expect(statuses(view)).toEqual(["iPhoneiOS 27Opening device…"]);
  expect(view.querySelector("[aria-label^='Step']")).toBeNull();
});
