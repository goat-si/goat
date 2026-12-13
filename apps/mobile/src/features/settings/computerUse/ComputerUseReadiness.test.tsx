// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../../state/query", () => ({
  useEnvironmentQuery: () => ({ data: null, error: null, isPending: false, refresh: vi.fn() }),
}));
vi.mock("../../../state/server", () => ({
  serverEnvironment: { computerUse: vi.fn() },
}));
vi.mock("../components/SettingsActionRow", () => ({ SettingsActionRow: () => null }));
vi.mock("../components/SettingsMotion", () => ({
  SettingsDisclosure: (props: {
    readonly collapsedLabel?: string;
    readonly expandedLabel?: string;
    readonly expanded: boolean;
    readonly onToggle: () => void;
    readonly children?: ReactNode;
  }) => (
    <div>
      <button type="button" onClick={props.onToggle}>
        {props.expanded ? props.expandedLabel : props.collapsedLabel}
      </button>
      {props.expanded ? props.children : null}
    </div>
  ),
}));
vi.mock("../components/SettingsSection", () => ({
  SettingsSection: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("./ComputerUseAdvancedRow", () => ({
  ComputerUseAdvancedRow: () => null,
  useComputerUseAdvanced: () => ({ expanded: false, toggle: vi.fn() }),
}));

import { ComputerUseReadiness } from "./ComputerUseReadiness";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("ComputerUseReadiness", () => {
  it("shows the owning host's unavailability reason on non-macOS hosts even when details are collapsed", () => {
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() => {
        root.render(
          <ComputerUseReadiness
            platform="other"
            tools="unavailable"
            failure="computer use permissions are not available on this host"
            display={{
              capability: "unavailable",
              reason: "computer use permissions are not available on this host",
            }}
            details={false}
          />,
        );
      });
      expect(container.textContent).toContain(
        "computer use permissions are not available on this host",
      );
      expect(container.textContent).not.toContain("Computer use setup needs attention.");
    } finally {
      act(() => root.unmount());
    }
  });
});
