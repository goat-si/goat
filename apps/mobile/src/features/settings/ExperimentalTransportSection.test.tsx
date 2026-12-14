// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { createMemoryKvBackend, resetHotShellStoreForTests } from "../../persistence/hot-shell-store";
import {
  markPenTransportRustActivated,
  penTransportLaunch,
  resetPenTransportSwitchForTests,
  setPenTransportPreference,
} from "../../connection/penTransportSwitch";

type SwitchRowProps = {
  readonly label: string;
  readonly subtitle?: string;
  readonly value: boolean;
  readonly onValueChange: (value: boolean) => void;
};

const lastSwitch = vi.hoisted(() => ({ props: null as SwitchRowProps | null }));

vi.mock("../../i18n/I18nProvider", () => ({
  useGT: () => (text: string) => text,
}));

vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({
    title,
    trailing,
    footer,
    children,
  }: {
    readonly title?: string;
    readonly trailing?: ReactNode;
    readonly footer?: string;
    readonly children?: ReactNode;
  }) => (
    <div>
      {title ? <span data-role="title">{title}</span> : null}
      {trailing}
      {children}
      {footer ? <span data-role="footer">{footer}</span> : null}
    </div>
  ),
}));

vi.mock("./components/SettingsStatusPill", () => ({
  SettingsStatusPill: ({ label }: { readonly label: string }) => (
    <span data-role="pill">{label}</span>
  ),
}));

vi.mock("./components/SettingsSwitchRow", () => ({
  SettingsSwitchRow: (props: SwitchRowProps) => {
    lastSwitch.props = props;
    return (
      <div>
        <span data-role="label">{props.label}</span>
        <span data-role="value">{String(props.value)}</span>
      </div>
    );
  },
}));

import { ExperimentalTransportSection } from "./ExperimentalTransportSection";

describe("ExperimentalTransportSection", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    container = document.createElement("div");
    root = createRoot(container);
    lastSwitch.props = null;
  });

  afterEach(() => {
    act(() => root.unmount());
    vi.unstubAllGlobals();
    resetHotShellStoreForTests();
    resetPenTransportSwitchForTests();
  });

  it("defaults to Go and switches to Restart required when toggled to Rust", () => {
    const kv = createMemoryKvBackend();
    penTransportLaunch({ kv, isDurable: () => true });

    act(() => root.render(<ExperimentalTransportSection />));
    expect(container.textContent).toContain("Experimental");
    expect(container.textContent).toContain("Rust Pen transport");
    expect(container.textContent).toContain("Go");
    expect(container.textContent).toContain("Running Go transport for this launch.");
    expect(lastSwitch.props?.value).toBe(false);

    act(() => {
      lastSwitch.props?.onValueChange(true);
    });
    expect(lastSwitch.props?.value).toBe(true);
    expect(container.textContent).toContain("Restart required");
    expect(container.textContent).toContain("Restart GOAT 2 to apply this transport change.");
  });

  it("shows Rolled back notice after 2-crash automatic rollback", () => {
    const kv = createMemoryKvBackend();
    const deps = { kv, isDurable: () => true };

    penTransportLaunch(deps);
    setPenTransportPreference("rust");

    // 2 crashes
    resetPenTransportSwitchForTests();
    penTransportLaunch(deps);
    markPenTransportRustActivated();
    resetPenTransportSwitchForTests();
    penTransportLaunch(deps);
    markPenTransportRustActivated();

    // 3rd launch rolls back automatically
    resetPenTransportSwitchForTests();
    penTransportLaunch(deps);

    act(() => root.render(<ExperimentalTransportSection />));
    expect(lastSwitch.props?.value).toBe(false);
    expect(container.textContent).toContain("Rolled back");
    expect(container.textContent).toContain(
      "Automatically switched back to Go after two failed starts.",
    );
  });
});
