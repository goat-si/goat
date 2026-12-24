// The boot screen shows before the account answers. main.tsx loads the person's language before the first render, so the
// boot screen never waits in front of English words. It does not start the language itself: every host screen imports it.
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { preloadStartLanguage } from "../i18n/startLanguage.ts";
import ko from "../i18n/translations/ko.ts";
import { BootScreen } from "./BootScreen.tsx";

const SETTINGS = "goat2:v1-client-settings";
const cleanups: Array<() => void> = [];
afterEach(() => { for (const cleanup of cleanups.splice(0)) cleanup(); });

it("speaks the person's language before the workspace is there", async () => {
  localStorage.setItem(SETTINGS, JSON.stringify({ language: "ko" }));
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  cleanups.push(() => { root.unmount(); host.remove(); localStorage.removeItem(SETTINGS); document.documentElement.lang = "en"; });
  // The way main.tsx mounts: the language first, then the first frame, which already speaks it.
  await preloadStartLanguage();
  root.render(<BootScreen phase="starting" />);
  await vi.waitFor(() => expect(host.querySelector("[role=status]")).not.toBeNull());
  expect(host.querySelector("[role=status]")?.textContent).toBe(ko["app.boot.starting"]);
});
