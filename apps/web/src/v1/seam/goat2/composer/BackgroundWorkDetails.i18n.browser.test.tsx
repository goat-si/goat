// UX audit R3: the background work dialog said "Background work" and "Started …" in English in every language, with the
// time in the browser's format. Its title and start line come from GOAT 2's catalogs, the time in the UI language.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import type { OrchestrationV2PendingBackgroundTask } from "@goat2/contracts";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index.ts";
import { BackgroundWorkDetails } from "../../../components/chat/BackgroundWorkDetails";
import { V1AppRootOverlay } from "../V1AppRootOverlay";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));

const startedAt = "2026-11-30T06:41:00.000Z";
const task = { taskId: "task-1", kind: "shell_command", command: "bun test --watch", description: "Watch tests", startedAt } as unknown as OrchestrationV2PendingBackgroundTask;

for (const c of [
  { locale: "ko", details: "세부 정보", title: "백그라운드 작업", started: (time: string) => time + "에 시작함" },
  { locale: "en", details: "Details", title: "Background work", started: (time: string) => "Started " + time },
] as const) {
  it(`${c.locale}: the dialog's title and start line are in the UI language`, async () => {
    await loadWebLocale(c.locale);
    setWebLocaleForTest(c.locale);
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(<V1AppRootOverlay><BackgroundWorkDetails tasks={[task]} /></V1AppRootOverlay>));
      await userEvent.click(page.getByRole("button", { name: c.details }));
      const dialog = page.getByRole("dialog");
      await expect.element(dialog.getByRole("heading", { name: c.title })).toBeVisible();
      const time = new Date(startedAt).toLocaleString(c.locale);
      await expect.element(dialog.getByText(c.started(time), { exact: true })).toBeVisible();
      await page.screenshot({ path: "../../../../../../../.vitest/background-work-" + c.locale + ".png" });
    } finally {
      await act(async () => root.unmount());
      host.remove();
    }
  });
}

