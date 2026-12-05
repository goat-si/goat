// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "./index";
import ko from "./translations/ko.json";
import { HostErrorText } from "./HostErrorText";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it("updates a displayed host failure when the language changes", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("en");
  const view = document.createElement("div"); document.body.appendChild(view); const root = createRoot(view);
  act(() => root.render(<HostErrorText message="Lost the connection to the host before it answered." />));
  expect(view.textContent).toBe("Lost the connection to the host before it answered.");
  act(() => setWebLocaleForTest("ko"));
  expect(view.textContent).toBe(ko["hostError.disconnected"]);
  act(() => root.unmount()); view.remove();
});
