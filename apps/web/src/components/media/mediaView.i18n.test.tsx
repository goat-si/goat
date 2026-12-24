// @vitest-environment jsdom
// The media viewers, their menu and its toasts speak the app's language.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { toastManager } from "~/components/ui/toast";
import { loadWebLocale, setWebLocaleForTest } from "~/i18n/index";
import { MediaActions } from "./MediaActions.tsx";
import { MediaImagePreview } from "./MediaImagePreview";
import { MediaVideoPlayer } from "./MediaVideoPlayer";
import { OpenMediaLink } from "./OpenMediaLink";

const show = vi.hoisted(() => vi.fn());
vi.mock("../../localApi", () => ({ readLocalApi: () => ({ contextMenu: { show } }) }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => { setWebLocaleForTest(null); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

it("shows the media viewers, their menu and a failed save in Korean", async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  vi.stubGlobal("fetch", async () => new Response(null, { status: 404 }));
  const add = vi.spyOn(toastManager, "add").mockReturnValue("toast");
  const update = vi.spyOn(toastManager, "update").mockImplementation(() => {});
  show.mockResolvedValue("save");
  const view = document.createElement("div");
  document.body.appendChild(view);
  const root = createRoot(view);
  await act(async () => root.render(
    <>
      <MediaImagePreview src="https://a.test/a.png" name="a.png" sourceFailed />
      <MediaImagePreview src={null} name="a.png" />
      <MediaVideoPlayer src={null} label="" sourceFailed onRetry={async () => null} />
      <MediaVideoPlayer src={null} label="clip" onOpen={() => {}} />
      <OpenMediaLink src="blob:https://a.test/1" kind="image" />
      <MediaActions source={{ kind: "video", name: "v.mp4", src: "https://a.test/v.mp4", reference: { kind: "url", url: "https://a.test/v.mp4" } }}>
        <button type="button" id="media" />
      </MediaActions>
    </>,
  ));
  for (const text of ["작업 공간의 이미지를 불러오지 못했어요.", "이미지 다시 시도", "브라우저에서 열기", "동영상을 사용할 수 없어요", "동영상 다시 시도", "이미지 다운로드"]) {
    expect(view.textContent).toContain(text);
  }
  const labels = [...view.querySelectorAll("[aria-label]")].map((node) => node.getAttribute("aria-label"));
  expect(labels).toEqual(expect.arrayContaining(["이미지 불러오는 중", "동영상 불러오는 중", "clip 재생"]));

  await act(async () => {
    view.querySelector("#media")!.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 }));
  });
  await vi.waitFor(() => expect(update).toHaveBeenCalled());
  expect(show.mock.calls[0]![0].map((item: { label: string }) => item.label)).toEqual(["URL 복사", "동영상 저장"]);
  expect(add.mock.calls[0]![0].title).toBe("동영상 다운로드 준비 중…");
  expect(update.mock.lastCall![1]).toMatchObject({
    title: "동영상을 저장하지 못했어요",
    description: "파일을 가져오지 못했어요(HTTP 404).",
  });
  act(() => root.unmount());
  view.remove();
});
