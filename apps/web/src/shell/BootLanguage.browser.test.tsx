// The boot screen shows before the account answers, and until then nothing had read the person's language: the chosen
// language (or the system's) came with the workspace, so everyone waited in front of English words.
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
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
  root.render(<BootScreen phase="starting" />);
  await vi.waitFor(() => expect(host.querySelector("[role=status]")?.textContent).toBe(ko["app.boot.starting"]), { timeout: 8_000 });
});
