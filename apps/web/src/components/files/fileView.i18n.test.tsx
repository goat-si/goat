// @vitest-environment jsdom
// File copy helpers, worker/font/mermaid error fallbacks, and shortcuts dialog.
import { ProjectReadFileError, type ProjectReadFileResult } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { toastManager } from "~/components/ui/toast";
import { copyFilePath } from "~/filePathCopy";
import { writeTextToClipboard } from "~/hooks/useCopyToClipboard";
import { V1I18n } from "~/i18n.tsx";
import { loadWebLocale, setWebLocaleForTest, webT } from "~/i18n/index";
import { FileShortcutsHelp } from "./FileShortcutsHelp";
import FontViewer from "./FontViewer";
import LargeTextViewer from "./LargeTextViewer";
import MermaidViewer from "./MermaidViewer";
import { formatFileCommentRange } from "./fileCommentAnnotations";
import { copyFileContents, copyFileNames } from "./fileContentsCopy";
import { copyFilePathsForCommand } from "./filePathCopyShortcut";
import { renderedToggleLabel } from "./filePreviewMode";

vi.mock("~/hooks/useSettings", () => ({ useClientSettings: () => false }));
vi.mock("~/hooks/useCopyToClipboard", async (original) => ({
  ...(await original<typeof import("~/hooks/useCopyToClipboard")>()),
  writeTextToClipboard: vi.fn(async () => true),
}));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
beforeEach(async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
});
afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

async function render(node: ReactNode): Promise<HTMLElement> {
  const view = document.createElement("div");
  document.body.appendChild(view);
  const root = createRoot(view);
  await act(async () => root.render(<V1I18n>{node}</V1I18n>));
  cleanup = () => {
    act(() => root.unmount());
    view.remove();
  };
  return view;
}

it("rejects unsafe Mermaid resource URLs", async () => {
  const view = await render(<MermaidViewer text="%%{init: {}}%%" />);
  expect(view.textContent).toContain("이 다이어그램에는 리소스 URL");
});

it("lists the file shortcuts in Korean", async () => {
  const view = await render(<FileShortcutsHelp />);
  await act(async () => view.querySelector("button")!.click());
  const rows = [...document.querySelectorAll("dt")].map((row) => row.textContent);
  expect(rows).toEqual(expect.arrayContaining(["행 사이 이동", "파일 검색 또는 열린 파일에서 찾기", "상대 경로 복사"]));
  expect(document.querySelector("dl")?.textContent).toContain("Shift+클릭");
});

it("shows the text worker's errors in Korean", async () => {
  class FailingWorker {
    listener: ((event: { data: unknown }) => void) | undefined;
    addEventListener(type: string, listener: (event: { data: unknown }) => void) {
      if (type === "message") this.listener = listener;
    }
    postMessage() {
      this.listener?.({ data: { type: "error", operation: "open", message: "This file contains binary data." } });
    }
    terminate() {}
  }
  vi.stubGlobal("Worker", FailingWorker);
  const view = await render(<LargeTextViewer name="a.txt" sizeBytes={0} delimiter={null} />);
  expect(view.textContent).toContain("이 파일에는 바이너리 데이터가 들어 있어요.");
});

it("shows a font that did not load in Korean", async () => {
  vi.stubGlobal("fetch", async () => new Response(null, { status: 404 }));
  const view = await render(<FontViewer src="/a.woff" name="a.woff" />);
  await vi.waitFor(() => expect(view.textContent).toContain("글꼴을 불러오지 못했어요. 저장한 뒤 다른 앱에서 여세요."));
});

it("labels the source toggle and a comment's lines in the given language", () => {
  expect(renderedToggleLabel(webT, "mermaid", true)).toBe("Mermaid 소스 보기");
  expect(formatFileCommentRange(3, 3, webT)).toBe("L3");
  expect(formatFileCommentRange(3, 5, webT)).toBe("L3~L5");
});

it("raises the copy toasts in Korean", async () => {
  const add = vi.spyOn(toastManager, "add").mockReturnValue("toast");
  const last = () => {
    const { title, description } = add.mock.lastCall![0];
    return [title, description];
  };
  await copyFilePath("a", "Relative path");
  expect(last()).toEqual(["상대 경로를 복사했어요", "a"]);
  await copyFilePath(["/a", "/b"], "Full path");
  expect(last()).toEqual(["전체 경로 2개를 복사했어요", "/a\n/b"]);
  vi.mocked(writeTextToClipboard).mockRejectedValueOnce("no");
  await copyFilePath("a", "Full path");
  expect(last()).toEqual(["전체 경로를 복사하지 못했어요", "오류가 발생했어요."]);
  await copyFilePathsForCommand("files.copyRelativePath", ["/x"], "/repo");
  expect(last()).toEqual(["복사할 상대 경로가 없어요", "이 항목은 /repo 밖에 있어요"]);
  await copyFilePathsForCommand("files.copyRelativePath", ["/x", "/repo/a"], "/repo");
  expect(last()).toEqual(["복사할 상대 경로가 없어요", "항목 2개 중 1개가 /repo 밖에 있어요"]);
  await copyFileNames(["/a", "/b"]);
  expect(last()).toEqual(["이름 2개를 복사했어요", "a\nb"]);
  await copyFileContents("a", { _tag: "Success", value: { contents: "", truncated: true } as ProjectReadFileResult });
  expect(last()).toEqual(["내용을 복사하지 않았어요", "이 파일은 너무 커서 전체를 복사할 수 없어요."]);
  await copyFileContents("a", { _tag: "Failure", error: new ProjectReadFileError({ cwd: "/repo", relativePath: "a", failure: "operation_failed" }) });
  expect(last()[1]).toBe("'/repo'에서 작업 공간 파일 'a'을(를) 읽지 못했어요.");
});
