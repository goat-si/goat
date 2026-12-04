import type { DesktopBridge } from "@goat/contracts";
import { expect, it, vi } from "vite-plus/test";
import { page } from "vite-plus/test/browser";

import { CLIENT_SETTINGS_STORAGE_KEY } from "../clientSettingsStorageKey";
import { showBootError } from "./bootError";

it("shows error details in the saved language before the workspace can mount", async () => {
  using _error = vi.spyOn(console, "error").mockImplementation(() => {});
  const shell = document.createElement("div");
  shell.id = "boot-shell";
  document.body.append(shell);
  const previous = localStorage.getItem(CLIENT_SETTINGS_STORAGE_KEY);
  try {
    for (const [language, copy, more] of [
      ["en", "Copy error details", "More options if it keeps failing"],
      ["zh", "复制错误详情", "问题持续时的更多选项"],
    ] as const) {
      localStorage.setItem(CLIENT_SETTINGS_STORAGE_KEY, JSON.stringify({ language }));
      showBootError("Example startup failure");
      const details = shell.querySelector("details")!;
      if (!details.open) await page.getByText(more, { exact: true }).click();
      await expect.element(page.getByRole("button", { name: copy })).toBeVisible();
      expect(details.querySelector("summary")?.textContent).toBe(more);
      expect(details.querySelector("pre")?.textContent).toContain("Example startup failure");
    }
  } finally {
    shell.remove();
    if (previous === null) localStorage.removeItem(CLIENT_SETTINGS_STORAGE_KEY);
    else localStorage.setItem(CLIENT_SETTINGS_STORAGE_KEY, previous);
  }
});

it("uses the desktop settings file for recovery even when the browser preference differs", async () => {
  using _error = vi.spyOn(console, "error").mockImplementation(() => {});
  const shell = document.createElement("div");
  shell.id = "boot-shell";
  document.body.append(shell);
  vi.stubGlobal("desktopBridge", {
    getClientSettings: async () => ({ language: "de" }),
    getUpdateState: () => new Promise(() => {}),
    onUpdateState: () => () => {},
  } satisfies Pick<DesktopBridge, "onUpdateState"> & Record<string, unknown>);
  try {
    showBootError("Example startup failure");
    await expect
      .element(page.getByRole("heading", { name: "GOAT konnte nicht gestartet werden" }))
      .toBeVisible();
  } finally {
    vi.unstubAllGlobals();
    shell.remove();
  }
});
