// @vitest-environment jsdom
// #6207: a subscription CLI row tells "Not installed", "Not signed in" and "Signed in" apart.
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  ScrollView: ({ children }: { children?: ReactNode }) => createElement("div", null, children),
  Pressable: ({ children }: { children?: ReactNode }) => createElement("button", null, children),
  Switch: ({ accessibilityLabel }: { accessibilityLabel?: string }) => createElement("input", { type: "checkbox", "aria-label": accessibilityLabel }),
  TextInput: () => createElement("input"),
}));
vi.mock("react-native-reanimated", () => ({
  default: { View: ({ children }: { children?: ReactNode }) => createElement("div", null, children) },
  FadeIn: { duration: () => ({ reduceMotion: () => undefined }) },
  ReduceMotion: { System: "system" },
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => createElement("span", null, children),
}));
vi.mock("../../components/ui/Sheet", () => ({
  Sheet: ({ children, title }: { children?: ReactNode; title: string }) => createElement("section", { "aria-label": title }, children),
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (s: string, options?: Record<string, unknown>) =>
    options ? s.replace(/\{(\w+)\}/g, (_, k: string) => String(options[k] ?? "")) : s,
}));

import type { MediaProviderStatus } from "@goat2/client";
import { MobileMediaProvidersSheet } from "./MobileMediaProvidersSheet";
import type { MobileMediaStudioController } from "./useMobileMediaStudio";

function cli(provider: string, displayName: string, extra: Partial<MediaProviderStatus>): MediaProviderStatus {
  return { provider, displayName, routeKind: "byos_cli", detected: false, enabled: true, ready: false, hasStoredKey: false, ...extra };
}

let cleanup = () => {};
afterEach(() => cleanup());

it("labels missing, signed-out and signed-in CLIs from the host's cliAuth, and falls back to detected", () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const providers = [
    cli("grok_cli", "Grok", { cliAuth: "not_installed" }),
    cli("codex_cli", "Codex", { cliAuth: "not_signed_in" }),
    cli("antigravity_cli", "Antigravity", { cliAuth: "signed_in", detected: true, ready: true }),
    cli("old_cli", "Older host CLI", { detected: true, ready: true }),
  ];
  const controller = { capabilities: { status: "ready", data: { models: [], providers }, error: null } } as unknown as MobileMediaStudioController;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  act(() => root.render(createElement(MobileMediaProvidersSheet, { controller, onClose: () => {} })));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  const row = (name: string) => [...host.querySelectorAll("span")].find((s) => s.textContent === name)?.nextElementSibling?.textContent;
  expect(row("Grok")).toBe("Not installed");
  expect(row("Codex")).toBe("Not signed in");
  expect(row("Antigravity")).toBe("Signed in");
  expect(row("Older host CLI")).toBe("Signed in");
});
