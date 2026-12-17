// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { HostExecutionMachineSetting } from "./HostExecutionMachineSetting";
const host = vi.hoisted(() => ({
  setting: "lab" as string | undefined,
  save: vi.fn(async (_: string) => true),
}));
vi.mock("../../state/execution-machine/useExecutionMachine", () => ({
  useExecutionMachine: () => ({
    primary: "studio",
    localNodeId: "studio",
    localName: "Studio",
    hubNodeId: null,
    fleetKnown: true,
    machines: [{ nodeId: "lab", name: "Lab", available: false }],
    settings: { defaultExecutionMachine: host.setting, canWrite: true },
    save: host.save,
  }),
}));
vi.mock("react-native", () => import("../terminal/rnDomTestDoubles.test-support"));
vi.mock("../../components/ui/AppText", async () => ({
  AppText: (await import("../terminal/rnDomTestDoubles.test-support")).Text,
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({ children }: { children: ReactNode }) => <section>{children}</section>,
}));
vi.mock("../../i18n/safeGT", async () => {
  const { gtStub } = await import("../terminal/rnDomTestDoubles.test-support");
  return { useSafeGT: () => gtStub };
});
it("shows the saved offline machine, resets to last and gates older hosts", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(() => root.render(<HostExecutionMachineSetting />));
  expect(container.textContent).toContain("Default machine");
  expect(container.textContent).toContain("Lab · Offline");
  const press = async (text: string) =>
    act(() =>
      [...container.querySelectorAll("button")].find((b) => b.textContent?.includes(text))!.click(),
    );
  await press("Default machine");
  await press("Hub");
  expect(host.save).toHaveBeenCalledWith("hub");
  await press("Reset to Last used");
  expect(host.save).toHaveBeenCalledWith("last");
  host.setting = undefined;
  await act(() => root.render(<HostExecutionMachineSetting />));
  expect(container.textContent).toContain("Update Studio to choose a default machine.");
  expect(container.querySelector("button")).toBeNull();
  await act(() => root.unmount());
});
