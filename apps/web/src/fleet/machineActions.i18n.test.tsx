// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import ko from "../i18n/translations/ko.json";
import { IdentityAlertList } from "./machineActions.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => setWebLocaleForTest(null));
it("labels security alerts in Korean", async () => {
  await loadWebLocale("ko"); setWebLocaleForTest("ko");
  const el = document.createElement("div"); const root = createRoot(el);
  const alerts = [{ key: "a", kind: "identity", tone: "destructive", label: "Alert", detail: "Detail", machine: { nodeId: "m", name: "Machine" } }] as Parameters<typeof IdentityAlertList>[0]["alerts"];
  act(() => root.render(<IdentityAlertList alerts={alerts} actions={{ trust() {}, forget() {}, pending: new Set(), errors: new Map() }} onOpenSettings={() => {}} />));
  const catalog: Record<string, string> = ko;
  expect(el.querySelector("section")?.getAttribute("aria-label")).toBe(catalog["settings.machines.securityAlerts"]);
  act(() => root.unmount());
});
