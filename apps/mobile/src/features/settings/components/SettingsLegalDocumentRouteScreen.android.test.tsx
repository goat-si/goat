// @vitest-environment jsdom
import React, { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  goBack: vi.fn(),
  openExternal: vi.fn(),
  appBarProps: null as Record<string, unknown> | null,
}));

vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  Pressable: ({ children, onPress }: { children?: ReactNode; onPress?: () => void }) => (
    <button onClick={onPress}>{children}</button>
  ),
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 24, left: 0 }),
}));

vi.mock("react-native-webview", () => ({
  WebView: () => <div data-testid="legal-webview" />,
}));

vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ goBack: mocks.goBack }),
}));

vi.mock("../../../lib/openExternalUrl", () => ({
  tryOpenExternalUrl: (url: string) => mocks.openExternal(url),
}));

vi.mock("../../../i18n/safeGT", () => ({
  useSafeGT: () => (s: string) => s,
}));

vi.mock("../../../components/ui/AppBar", () => ({
  AppBar: (props: Record<string, unknown>) => {
    mocks.appBarProps = props;
    return <div data-testid="android-app-bar">{String(props.title ?? "")}</div>;
  },
}));

vi.mock("../../../components/ui/SheetHeader", () => ({
  SheetCloseButton: () => null,
}));

vi.mock("../../../components/ui/Button", () => ({
  Button: ({ label }: { label: string }) => <button>{label}</button>,
}));

vi.mock("../../../components/ui/IconButton", () => ({
  IconButton: () => null,
}));

vi.mock("../../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => null,
}));

vi.mock("../../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));

vi.mock("../../../components/ui/LoadingStrip", () => ({
  LoadingStrip: () => null,
}));

vi.mock("../../../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));

vi.mock("../../../native/StackHeader", () => ({
  NativeStackScreenOptions: () => null,
}));

import { SettingsLegalDocumentRouteScreen } from "./SettingsLegalDocumentRouteScreen";
import { LEGAL_URL } from "../lib/legal-document-url";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("SettingsLegalDocumentRouteScreen (Android)", () => {
  let host: HTMLDivElement | null = null;
  let root: ReturnType<typeof createRoot> | null = null;

  afterEach(() => {
    if (root) {
      act(() => root?.unmount());
      root = null;
    }
    host?.remove();
    host = null;
    mocks.appBarProps = null;
    mocks.goBack.mockReset();
    mocks.openExternal.mockReset();
  });

  it("renders Material 3 AppBar with back navigation and external browser action on Android", () => {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);

    act(() => {
      root?.render(
        <SettingsLegalDocumentRouteScreen documentName="Legal" documentUrl={LEGAL_URL} />,
      );
    });

    expect(host.querySelector('[data-testid="android-app-bar"]')).not.toBeNull();
    expect(mocks.appBarProps?.title).toBe("Legal");
    const onBack = mocks.appBarProps?.onBack as (() => void) | undefined;
    expect(onBack).toBeTypeOf("function");
    onBack?.();
    expect(mocks.goBack).toHaveBeenCalledOnce();

    const actions = mocks.appBarProps?.actions as Array<{ onPress: () => void }> | undefined;
    expect(actions?.length).toBe(1);
    actions?.[0]?.onPress();
    expect(mocks.openExternal).toHaveBeenCalledWith(LEGAL_URL);
  });
});
