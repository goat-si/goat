// @vitest-environment jsdom
// The diff views' labels, empty states and comment form speak the app's language.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { DiffFilePathCopyButton } from "~/components/DiffFilePathCopyButton";
import { loadWebLocale, setWebLocaleForTest } from "~/i18n/index";
import { getRenderablePatch } from "~/lib/diffRendering";
import { DiffCommentAnnotation } from "./DiffCommentAnnotation";
import { DiffFileCollapseToggle } from "./DiffFileCollapseToggle";
import { DiffFileLoadingBoundary } from "./DiffFileLoadingBoundary";
import { DiffFileTree } from "./DiffFileTree";
import { DiffPanelAwaitingCheckpoint } from "./DiffPanelTurn";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => { setWebLocaleForTest(null); });

it("shows the diff views in Korean and follows a language change", async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  const view = document.createElement("div");
  document.body.appendChild(view);
  const root = createRoot(view);
  const noop = () => {};
  await act(async () => root.render(
    <>
      <DiffFilePathCopyButton filePath="a.ts" />
      <DiffFileCollapseToggle filePath="a.ts" fileKey="a" collapsed unavailable={false} iconClassName="" onToggle={noop} />
      <DiffFileLoadingBoundary load={noop} count={0} />
      <DiffFileTree entries={[]} onSelectFile={noop} ariaLabel="tree" />
      <DiffPanelAwaitingCheckpoint runActive />
      <DiffPanelAwaitingCheckpoint runActive={false} />
      <DiffCommentAnnotation kind="draft" rangeLabel="L1" text="" onCancel={noop} onComment={noop} />
      <DiffCommentAnnotation kind="comment" rangeLabel="L1" text="hi" onCancel={noop} onComment={noop} onDelete={noop} />
    </>,
  ));
  const labels = () => [...view.querySelectorAll("[aria-label]")].map((node) => node.getAttribute("aria-label"));
  expect(labels()).toEqual(expect.arrayContaining([
    "파일 경로 복사", "a.ts 펼치기", "변경 사항을 불러오는 중…", "변경된 파일 필터", "L1 줄에 댓글 달기", "댓글 삭제",
  ]));
  expect(view.querySelector("textarea")?.placeholder).toBe("댓글 추가…");
  for (const text of ["이 diff에는 파일이 없어요.", "이 턴이 끝나면 변경 사항이 여기에 표시돼요.", "이 턴의 체크포인트가 아직 없어요.", "⌘/Ctrl Enter로 보내기", "댓글 달기"]) {
    expect(view.textContent).toContain(text);
  }

  await act(async () => setWebLocaleForTest("en"));
  expect(labels()).toEqual(expect.arrayContaining(["Copy file path", "Expand a.ts", "Loading diff…", "Comment on lines L1"]));
  expect(view.textContent).toContain("No files in this diff.");
  act(() => root.unmount());
  view.remove();
});

it("reads a raw patch's reason in the current language, also when the patch was parsed before the change", async () => {
  await loadWebLocale("ko");
  const patch = getRenderablePatch("not a patch", "diff-view-i18n");
  if (patch?.kind !== "raw") throw new Error("expected a raw patch");
  expect(patch.reason).toBe("Unsupported diff format. Showing raw patch.");
  setWebLocaleForTest("ko");
  expect(patch.reason).toBe("지원하지 않는 diff 형식이라 원본 패치를 보여 드려요.");
});
