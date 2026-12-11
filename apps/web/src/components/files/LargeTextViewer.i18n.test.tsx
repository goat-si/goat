// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "~/i18n/index";
import LargeTextViewer from "./LargeTextViewer";

vi.mock("~/hooks/useSettings", () => ({ useClientSettings: () => false }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => { setWebLocaleForTest(null); vi.unstubAllGlobals(); });
it("shows an empty large file in Japanese", async () => {
  class FakeWorker {
    listener: ((event: { data: unknown }) => void) | undefined;
    addEventListener(type: string, listener: (event: { data: unknown }) => void) { if (type === "message") this.listener = listener; }
    postMessage() { this.listener?.({ data: { type: "meta", count: 0, columns: 0, columnsTruncated: false, complete: true, sizeBytes: 0 } }); }
    terminate() {}
  }
  vi.stubGlobal("Worker", FakeWorker);
  await loadWebLocale("ja"); setWebLocaleForTest("ja");
  const view = document.createElement("div"); document.body.appendChild(view); const root = createRoot(view);
  await act(async () => root.render(<LargeTextViewer name="empty.txt" sizeBytes={0} delimiter={null} />));
  expect(view.textContent).toContain("このファイルは空です。");
  act(() => root.unmount()); view.remove();
});
