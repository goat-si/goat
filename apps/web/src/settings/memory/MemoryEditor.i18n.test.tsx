// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";
import ko from "../../i18n/translations/ko.json";
import { MemoryEditor } from "./MemoryEditor.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it("labels the edited file in Korean", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const el = document.createElement("div"); const root = createRoot(el);
  act(() => root.render(<MemoryEditor path="USER.md" initialContent="" saving={false} error={null} conflict={null} requireShrinkConfirm={false} onCancel={() => {}} onSave={() => {}} onLoadTheirs={() => {}} onKeepMine={() => {}} onDismissShrinkPrompt={() => {}} />));
  const catalog: Record<string, string> = ko;
  expect(el.querySelector("section")?.getAttribute("aria-label")).toBe(catalog["settings.memory.editor.editing"]?.replace("{path}", "USER.md"));
  act(() => root.unmount());
});
