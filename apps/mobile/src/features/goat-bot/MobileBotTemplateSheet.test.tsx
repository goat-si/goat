// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  ScrollView: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Text: (props: { children?: ReactNode }) => <span>{props.children}</span>,
  TextInput: (props: { value?: string; onChangeText?: (value: string) => void; accessibilityLabel?: string }) => (
    <input
      aria-label={props.accessibilityLabel}
      value={props.value ?? ""}
      onChange={(e) => props.onChangeText?.(e.target.value)}
    />
  ),
  Pressable: (props: {
    children?: ReactNode;
    accessibilityLabel?: string;
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/AdaptiveSheetContainer", () => ({
  AdaptiveSheetContainer: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("./MobileSheetSafeArea", () => ({
  MobileSheetSafeArea: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../components/ui/SheetHeader", () => ({
  SheetHeader: (props: {
    title: string;
    onCancel?: () => void;
    accessibilityLabel?: string;
    onBack?: () => void;
    backAccessibilityLabel?: string;
  }) => (
    <header data-testid="template-sheet-header" data-title={props.title}>
      {props.onBack ? (
        <button type="button" aria-label={props.backAccessibilityLabel} onClick={props.onBack}>
          Back
        </button>
      ) : null}
      {props.onCancel ? (
        <button type="button" aria-label={props.accessibilityLabel} onClick={props.onCancel}>
          Cancel
        </button>
      ) : null}
    </header>
  ),
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string) => source,
}));
vi.mock("./useBotCreationMachine", () => ({
  useBotCreationMachine: () => ({
    environmentId: "env-1",
    manage: { canCreate: true, canUseTemplates: true, createTemplate: vi.fn() },
    row: null,
  }),
}));
vi.mock("../../lib/uuid", () => ({
  uuidv4: () => "test-uuid",
}));

import { MobileBotTemplateSheet } from "./MobileBotTemplateSheet";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("MobileBotTemplateSheet", () => {
  it("pins Cancel and step-2 Back outside the ScrollView", () => {
    const close = vi.fn();
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(
        <MobileBotTemplateSheet
          canCreate={() => true}
          close={close}
          openBot={vi.fn()}
        />,
      );
    });

    const header = host.querySelector('[data-testid="template-sheet-header"]');
    const scroll = host.querySelector('[data-testid="bot-template-sheet-scroll"]');
    const cancel = host.querySelector<HTMLButtonElement>('button[aria-label="Cancel"]');
    expect(header?.contains(cancel!)).toBe(true);
    expect(scroll?.contains(cancel!)).toBe(false);

    // Select first template -> step 2 pins "Choose another template" back button outside ScrollView.
    const firstTemplate = scroll?.querySelector("button");
    expect(firstTemplate).not.toBeNull();
    act(() => firstTemplate?.click());

    const back = host.querySelector<HTMLButtonElement>('button[aria-label="Choose another template"]');
    expect(back).not.toBeNull();
    expect(header?.contains(back!)).toBe(true);
    expect(scroll?.contains(back!)).toBe(false);

    act(() => back?.click());
    expect(host.querySelector('button[aria-label="Choose another template"]')).toBeNull();

    act(() => cancel?.click());
    expect(close).toHaveBeenCalledOnce();
    act(() => root.unmount());
  });
});
