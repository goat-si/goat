// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ReportProblemDialog } from "./ReportProblemDialog.tsx";
import {
  closeHelpDialogs,
  openReportProblem,
} from "./helpDialogsStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

function renderIntoBody(node: React.ReactNode): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(node);
  });
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  return container;
}

beforeEach(() => {
  setWebLocaleForTest("en");
  closeHelpDialogs();
});

afterEach(() => {
  while (cleanups.length > 0) cleanups.pop()?.();
  closeHelpDialogs();
  setWebLocaleForTest(null);
});

describe("ReportProblemDialog", () => {
  it("defaults diagnostics/outline ON, transcript OFF, and inspects offline fallback without attaching raw transcript", async () => {
    openReportProblem();
    const container = renderIntoBody(
      <ReportProblemDialog open activeThreadId="thr_demo_1" build="abc1234 · goat2" />,
    );

    const diagBox = container.querySelector<HTMLInputElement>('[data-report-toggle="diagnostics"]');
    const outlineBox = container.querySelector<HTMLInputElement>('[data-report-toggle="outline"]');
    const transcriptBox = container.querySelector<HTMLInputElement>('[data-report-toggle="transcript"]');

    expect(diagBox?.checked).toBe(true);
    expect(outlineBox?.checked).toBe(true);
    expect(transcriptBox?.checked).toBe(false);

    const previewBtn = container.querySelector<HTMLButtonElement>("[data-report-preview-toggle]");
    await act(async () => {
      previewBtn?.click();
    });

    const preview = container.querySelector("[data-report-preview]");
    expect(preview).not.toBeNull();
    expect(preview?.textContent).toContain("Offline or demo mode");
    expect(preview?.textContent).not.toContain("thr_demo_1");

    const jsonBtn = container.querySelector<HTMLButtonElement>('[data-report-preview-format="json"]');
    act(() => {
      jsonBtn?.click();
    });
    expect(preview?.textContent).toContain('"schemaVersion": 1');
    expect(preview?.textContent).toContain('"category": "broken"');

    // Switching category while preview is open immediately refreshes the shown bundle.
    const otherBtn = container.querySelector<HTMLButtonElement>('[data-report-category="other"]');
    await act(async () => {
      otherBtn?.click();
    });
    expect(preview?.textContent).toContain('"category": "other"');
  });
});
