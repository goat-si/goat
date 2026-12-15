// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  Pressable: ({ children, accessibilityLabel }: { children?: ReactNode; accessibilityLabel?: string }) => (
    <button type="button" aria-label={accessibilityLabel}>
      {children}
    </button>
  ),
}));
vi.mock("../../components/EnvironmentMachineSymbol", () => ({ EnvironmentMachineSymbol: () => null }));
vi.mock("../../components/ui/AppText", () => ({ AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span> }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../connection/ConnectionStatusDot", () => ({ ConnectionStatusDot: () => null }));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, options?: Record<string, unknown>) =>
    "KO:" + source.replace(/\{(\w+)\}/g, (_, key: string) => String(options?.[key] ?? "")),
}));

import { DraftEnvironmentControl } from "./DraftEnvironmentControl";

// The first thread's target line read "on <machine>" in English on a Korean phone.
it("names the target machine and its state through the translator", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() =>
    root.render(
      <DraftEnvironmentControl
        label="Studio"
        connectionState="reconnecting"
        machineKind="laptop"
        disabled={false}
        onChooseEnvironment={() => {}}
      />,
    ),
  );
  expect(container.textContent).toBe("KO:on Studio");
  expect(container.querySelector("button")?.getAttribute("aria-label")).toBe("KO:Choose environment, Studio, offline");
  act(() => root.unmount());
  vi.unstubAllGlobals();
});
