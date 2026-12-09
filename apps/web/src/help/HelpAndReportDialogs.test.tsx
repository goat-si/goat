// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { HelpDocsDialog } from "./HelpDocsDialog.tsx";
import { ReportProblemDialog } from "./ReportProblemDialog.tsx";
import {
  closeHelpDialogs,
  openHelpDocs,
  openReportProblem,
  readHelpDialogsState,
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

describe("HelpDocsDialog", () => {
  it("switches topics, shows no-SSH computer pairing guidance, and deep-links to Settings › Machines", () => {
    const onOpenSettings = vi.fn();
    openHelpDocs("connecting-computers");
    const container = renderIntoBody(
      <HelpDocsDialog open topic="connecting-computers" onOpenSettings={onOpenSettings} />,
    );
    expect(container.textContent).toContain("Connect computers & mobile");
    expect(container.textContent).toContain("no SSH setup needed");

    const primaryAction = container.querySelector<HTMLButtonElement>("[data-help-docs-primary-action]");
    expect(primaryAction).not.toBeNull();
    act(() => {
      primaryAction?.click();
    });
    expect(onOpenSettings).toHaveBeenCalledWith("/settings/machines", undefined);
    expect(readHelpDialogsState().helpOpen).toBe(false);
  });

  it("opens Report a Problem directly from HelpDocsDialog", () => {
    const onOpenSettings = vi.fn();
    openHelpDocs("capabilities");
    const container = renderIntoBody(
      <HelpDocsDialog open topic="capabilities" onOpenSettings={onOpenSettings} />,
    );
    const reportBtn = container.querySelector<HTMLButtonElement>("[data-help-docs-open-report]");
    act(() => {
      reportBtn?.click();
    });
    expect(readHelpDialogsState().reportOpen).toBe(true);
    expect(readHelpDialogsState().helpOpen).toBe(false);
  });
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

  it("renders Korean UI copy when locale is ko", async () => {
    await loadWebLocale("ko");
    setWebLocaleForTest("ko");
    openReportProblem();
    const container = renderIntoBody(
      <ReportProblemDialog open activeThreadId={null} build="Demo" />,
    );
    expect(container.textContent).toContain("문제 제기하기");
    expect(container.textContent).toContain("GitHub 계정이 필요 없어요");
  });
});
