// A Hangul file after a frozen download. A file of its own, because the pack session of a page lives as long as the page.
import init, { HwpDocument } from "@rhwp/core";
import wasmUrl from "@rhwp/core/rhwp_bg.wasm?url";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import "../app.css";
import "../index.css";
import { OfficeFilePreview } from "../components/files/OfficeFilePreview.tsx";
import { V1I18n } from "../i18n.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

// The page's own session with shorter limits, and every worker it starts blocks as soon as it writes.
vi.mock(import("../office-pack/officePackSession.ts"), async (load) => {
  const actual = await load();
  const { BLOCKED_WRITE, faultyOfficePackWorker } = await import("../test/faultyOfficePackWorker.ts");
  const session = actual.createOfficePackSession("hangul", faultyOfficePackWorker(BLOCKED_WRITE), { working: 3_000, waiting: 5_000 });
  return { ...actual, officePackSession: (pack) => (pack === "hangul" ? session : actual.officePackSession(pack)) };
});

it("opens a .hwp file with Try again after the download froze, although the storage still blocks", async () => {
  await init({ module_or_path: wasmUrl });
  const context = new OffscreenCanvas(1, 1).getContext("2d")!;
  (globalThis as Record<string, unknown>).measureTextWidth = (font: string, text: string) => {
    context.font = font;
    return context.measureText(text).width;
  };
  const sample = HwpDocument.createEmpty();
  sample.createBlankDocument();
  sample.insertText(0, 0, 0, "\uB2E4\uC2DC \uC5F4\uAE30");
  const src = URL.createObjectURL(new Blob([new Uint8Array(sample.exportHwp())]));
  const container = document.createElement("div");
  container.style.cssText = "display:flex;flex-direction:column;width:800px;height:700px";
  document.body.append(container);
  const root = createRoot(container);
  act(() =>
    root.render(
      <V1I18n>
        <OfficeFilePreview src={src} name="sample.hwp" kind="hwp" />
      </V1I18n>,
    ),
  );
  const text = () => container.textContent ?? "";
  try {
    await expect.poll(text, { timeout: 20_000 }).toContain("Could not get the document viewer");
    const retry = [...container.querySelectorAll("button")].find((button) => button.textContent === "Try again");
    act(() => retry?.click());
    await expect.poll(text, { timeout: 60_000 }).toContain("\uB2E4\uC2DC \uC5F4\uAE30");
    expect(container.querySelector("[data-office-pages] canvas")).not.toBeNull();
    expect(text()).toContain("could not keep the viewer");
  } finally {
    act(() => root.unmount());
    container.remove();
    URL.revokeObjectURL(src);
  }
}, 90_000);
