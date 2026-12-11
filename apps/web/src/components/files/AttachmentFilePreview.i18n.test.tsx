// @vitest-environment jsdom
// Wave 6 PR-048: the attachment preview's toolbar and fallback speak the app's language.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "~/i18n/index";
import { AttachmentFilePreview } from "./AttachmentFilePreview";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => { setWebLocaleForTest(null); });

it("shows the no-preview fallback and its actions in Japanese", async () => {
  await loadWebLocale("ja");
  setWebLocaleForTest("ja");
  if (!URL.createObjectURL) Object.assign(URL, { createObjectURL: () => "blob:test", revokeObjectURL: () => {} });
  const view = document.createElement("div");
  document.body.appendChild(view);
  const root = createRoot(view);
  const file = new File(["x"], "data.bin", { type: "application/octet-stream" });
  await act(async () => root.render(<AttachmentFilePreview name="data.bin" mimeType="application/octet-stream" sizeBytes={1} file={file} onClose={() => {}} />));
  expect(view.textContent).toContain("このファイルはプレビューできません");
  expect(view.textContent).toContain("bin ファイルに対応したアプリで開いてください");
  expect(view.textContent).toContain("添付ファイル");
  const labels = [...view.querySelectorAll("button")].map((b) => b.getAttribute("aria-label"));
  expect(labels).toContain("ファイルを保存");
  expect(labels).toContain("閉じる");
  act(() => root.unmount());
  view.remove();
});

