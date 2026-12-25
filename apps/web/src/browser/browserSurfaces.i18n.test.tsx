// @vitest-environment jsdom
// The Browser tab's chrome, device toolbar, address suggestions and error texts in the interface language.
import { ThreadId, PreviewCaptureFailure } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import * as Cause from "effect/Cause";
import { act, createElement, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { buildBrowserAddressSuggestions } from "../components/preview/browserAddressSuggestions";
import { revealInFileExplorerLabel, revealInFileExplorerLabelForKind, revealInFileExplorerLabelForOs } from "../components/preview/fileExplorerLabel";
import { unwrapPreviewCaptureResult } from "../components/preview/previewBridge";
import { PreviewChromeRow } from "../components/preview/PreviewChromeRow";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { loadWebLocale, setWebLocaleForTest, webT } from "../i18n/index.ts";
import { shownCardTarget } from "../preview-sessions/shownCardTarget";
import { displayBrowserTarget } from "../preview-sessions/useComputerUseSessions";
import { previewEnvironment } from "../state/preview";
import { V1Boundary } from "../surfaces";
import { BrowserDeviceToolbar } from "./BrowserDeviceToolbar";
import { BrowserRecordingOperationError } from "./browserRecording";
import { BrowserViewportResizeHandles } from "./BrowserViewportResizeHandles";
import { previewCaptureErrorText } from "./previewCaptureErrorText";
import { remoteBrowserErrorMessage } from "./remoteBrowserInput";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
function mount(node: ReactElement): HTMLElement {
  const host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root?.render(createElement(V1Boundary, null, node)));
  return host;
}
const names = (host: HTMLElement) => [...host.querySelectorAll("[aria-label]")].map((node) => node.getAttribute("aria-label"));

beforeAll(() => loadWebLocale("ko"));
beforeEach(() => setWebLocaleForTest("ko"));
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
});

const chrome = (extra: Partial<Parameters<typeof PreviewChromeRow>[0]> = {}) =>
  createElement(PreviewChromeRow, {
    addressKey: "tab", threadRef: scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t1")), tabId: "tab", tabs: [], history: [],
    onActivateTab: () => true, url: "https://example.com", loading: false, canGoBack: true, canGoForward: true, refreshDisabled: false,
    onBack: vi.fn(), onForward: vi.fn(), onRefresh: vi.fn(), onSubmit: vi.fn(), onPickElement: vi.fn(), onCapture: vi.fn(),
    onPictureInPicture: vi.fn(), ...extra,
  });

it("names the browser chrome in Korean and follows a language change", () => {
  const host = mount(chrome());
  expect(names(host)).toEqual(expect.arrayContaining(["탐색", "뒤로", "앞으로", "새로고침", "미리보기에 주석 달기", "스크린샷 찍기", "채팅 위에 미리보기 띄우기"]));
  act(() => setWebLocaleForTest("en"));
  expect(names(host)).toEqual(expect.arrayContaining(["Navigation", "Back", "Forward", "Refresh", "Annotate preview", "Capture screenshot", "Float preview over chat"]));
});

it("names the active states of the browser chrome in Korean", () => {
  const host = mount(chrome({ loading: true, onStopLoading: vi.fn(), pickActive: true, recording: true, pictureInPicture: true }));
  expect(names(host)).toEqual(expect.arrayContaining(["중지", "주석 취소", "녹화 중지", "띄운 미리보기 닫기"]));
});

it("shows the device toolbar in Korean, the selected preset included", () => {
  const host = mount(createElement(BrowserDeviceToolbar, {
    setting: { _tag: "freeform", width: 400, height: 800 }, width: 800, aspectRatio: null, onAspectRatioChange: vi.fn(), onChange: async () => undefined,
  }));
  expect(host.textContent).toContain("크기");
  expect(host.textContent).toContain("반응형");
  expect(names(host)).toEqual(expect.arrayContaining([
    "브라우저 기기 도구 모음", "브라우저 기기 프리셋", "뷰포트 크기", "뷰포트 너비", "뷰포트 높이", "뷰포트 비율 고정", "뷰포트 회전", "기기 도구 모음 닫기",
  ]));
});

it("names every resize handle as one Korean sentence", () => {
  const host = mount(createElement(BrowserViewportResizeHandles, {
    layout: { viewportX: 0, viewportY: 0, viewportWidth: 10, viewportHeight: 10 } as Parameters<typeof BrowserViewportResizeHandles>[0]["layout"],
    activeDirection: null, onPointerDown: vi.fn(), onKeyDown: vi.fn(),
  }));
  expect(names(host)).toHaveLength(5);
  for (const name of names(host)) expect(name).toMatch(/브라우저 뷰포트 크기 조절\. 화살표 키로 크기를 조절하세요\.$/);
});

it("builds address suggestions with the translator it is given", () => {
  const titles = (query: string) => buildBrowserAddressSuggestions({ query, currentUrl: "", activeTabId: null, tabs: [], history: [] }, webT).map(({ title }) => title);
  expect(titles("goat news")).toEqual(["“goat news” 검색"]);
  expect(titles("https://example.com/")).toEqual(["https://example.com/(으)로 이동"]);
});

it("names the file manager and a tab without a page in Korean", () => {
  expect(revealInFileExplorerLabel("MacIntel")).toBe("Finder에서 보기");
  expect(revealInFileExplorerLabelForOs("windows")).toBe("파일 탐색기에서 보기");
  expect(revealInFileExplorerLabelForKind("file-manager" as never)).toBe("파일에서 보기");
  expect(displayBrowserTarget(null)).toBe("Browser");
  expect(shownCardTarget({ kind: "browser", target: "Browser" }, webT)).toBe("브라우저");
  expect(shownCardTarget({ kind: "desktop", target: "Browser" }, webT)).toBe("Browser");
});

it("words capture, recording and preview failures in Korean and keeps their English", async () => {
  const thrown = (result: unknown): unknown => {
    try {
      return unwrapPreviewCaptureResult(result);
    } catch (error) {
      return error;
    }
  };
  const redaction = thrown({ _tag: "PreviewCaptureFailure", reason: "redaction-refused", stage: "recording-start" });
  const failures = [redaction, ...(["renderer-unavailable", "capture-unavailable", "capture-timeout", "recording-conflict", "capture-failed"] as const)
    .map((reason) => new PreviewCaptureFailure({ reason, stage: "screenshot" }))];
  for (const failure of failures) expect(previewCaptureErrorText(failure)).toMatch(/[가-힣]/);
  expect(previewCaptureErrorText(new Error("other"))).toBeNull();
  expect(new BrowserRecordingOperationError({ operation: "save-artifact", tabId: "t", cause: null }).message).toBe("탭 t의 브라우저 녹화 작업 save-artifact이(가) 실패했어요.");
  expect(remoteBrowserErrorMessage({ error: { reason: "bad_frame" } }, "")).toMatch(/업데이트해 주세요/);
  const opened = await previewEnvironment.open.run(undefined as never, {});
  expect(opened._tag === "Failure" ? (Cause.squash(opened.cause) as Error).message : "").toBe("인앱 브라우저를 열려면 스레드와 올바른 웹 URL이 필요해요.");
  setWebLocaleForTest("en");
  for (const failure of failures) expect(previewCaptureErrorText(failure)).toBe((failure as Error).message);
});
