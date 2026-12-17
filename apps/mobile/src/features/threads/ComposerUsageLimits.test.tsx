// @vitest-environment jsdom
import { EnvironmentId, type UsageLimitsReport } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode; testID?: string; style?: { maxHeight?: number } }) => (
    <div data-testid={props.testID} data-max-height={props.style?.maxHeight}>
      {props.children}
    </div>
  ),
  ScrollView: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    accessibilityLabel?: string;
    onPress?: () => void;
  }) => (
    <button type="button" aria-label={props.accessibilityLabel} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../usage/UsageLimitsSection", () => ({
  AccountLimits: (props: { instanceLabel?: string; limits: { windows?: unknown[] } }) =>
    props.limits.windows?.length ? <div data-testid="account-limits">{props.instanceLabel}</div> : null,
  ResetCredits: () => null,
}));

import { ComposerUsageLimits } from "./ComposerUsageLimits";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("ComposerUsageLimits", () => {
  it("pins the dismiss button outside the scroll container and keeps it visible even when the first account renders null", () => {
    const onClose = vi.fn();
    const report = {
      createdAt: "2026-12-18T00:00:00.000Z",
      accounts: [
        {
          id: "acc-empty",
          driver: "codex",
          label: "Codex Empty",
          limits: { windows: [] },
        },
        {
          id: "acc-full",
          driver: "codex",
          label: "Codex Active",
          limits: { windows: [{ id: "w1" }] },
        },
      ],
      notices: ["Notice line"],
    } as unknown as UsageLimitsReport;

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(
        <ComposerUsageLimits
          report={report}
          environmentId={EnvironmentId.make("env-1")}
          maxHeight={260}
          onClose={onClose}
        />,
      );
    });

    const card = host.querySelector('[data-testid="composer-usage-limits"]');
    const header = host.querySelector('[data-testid="composer-usage-limits-header"]');
    const scroll = host.querySelector('[data-testid="composer-usage-limits-scroll"]');
    const dismiss = host.querySelector<HTMLButtonElement>('button[aria-label="Dismiss usage limits"]');

    expect(card?.getAttribute("data-max-height")).toBe("260");
    expect(header).not.toBeNull();
    expect(scroll).not.toBeNull();
    expect(dismiss).not.toBeNull();
    expect(header?.contains(dismiss!)).toBe(true);
    expect(scroll?.contains(dismiss!)).toBe(false);

    act(() => dismiss?.click());
    expect(onClose).toHaveBeenCalledOnce();
    act(() => root.unmount());
  });
});
