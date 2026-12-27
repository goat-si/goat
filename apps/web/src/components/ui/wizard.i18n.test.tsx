// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../i18n/index.ts";
import ko from "../../i18n/translations/ko.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import { AboutVersionTitle } from "../settings/AboutVersionTitle";
import { WizardSteps } from "./wizard";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const korean: Record<string, string> = ko;
let host: HTMLDivElement;
let root: Root;
beforeEach(async () => {
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  setWebLocaleForTest(null);
});
/** Everything a person reads or hears: text and accessible names. */
async function shown(node: ReactNode): Promise<string[]> {
  await act(async () => root.render(<V1Boundary>{node}</V1Boundary>));
  return [host.textContent ?? "", ...[...host.querySelectorAll("[aria-label]")].map((element) => element.getAttribute("aria-label") ?? "")];
}

it("names each wizard step with its number and its summary", async () => {
  const names = await shown(<WizardSteps steps={["A", "B"]} currentStep={1} summaries={["x", null]} />);
  expect(names).toEqual(expect.arrayContaining(["Setup progress", "A, step 1, x", "B, step 2"]));
});

it("offers to copy the version in Korean", async () => {
  const copy = (korean["providerSetup.copyVersion"] ?? "").replace("{version}", "").trim().split(" ")[0] ?? "";
  expect(copy).toMatch(/[\uac00-\ud7a3]/u);
  expect((await shown(<AboutVersionTitle />)).join("\n")).toContain(copy);
});
