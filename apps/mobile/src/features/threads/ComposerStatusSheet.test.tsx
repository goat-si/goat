// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { ProviderDriverKind, ProviderInstanceId } from "@goat2/contracts";

vi.mock("react-native", () => ({
  View: ({ children, accessibilityLabel }: { children?: ReactNode; accessibilityLabel?: string }) =>
    createElement("div", { "aria-label": accessibilityLabel }, children),
  Pressable: ({
    children,
    onPress,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityLabel?: string;
  }) =>
    createElement(
      "button",
      { type: "button", onClick: onPress, "aria-label": accessibilityLabel },
      children,
    ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => createElement("span", null, children),
}));

import {
  __resetMobileComposerStatusSheetForTests,
  buildMobileComposerStatusSnapshot,
  ComposerStatusSheet,
  openMobileComposerStatusSheet,
} from "./ComposerStatusSheet";

describe("ComposerStatusSheet (/status)", () => {
  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    __resetMobileComposerStatusSheetForTests();
  });

  afterEach(() => {
    __resetMobileComposerStatusSheetForTests();
    vi.unstubAllGlobals();
  });

  it("formats provider/model, machine, workspace/branch, and context usage accurately", () => {
    const snapshot = buildMobileComposerStatusSnapshot({
      selectedThread: {
        modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5.5" },
        branch: "goat2_mobile_ui_m4",
        worktreePath: "/repo/wt",
      },
      selectedProviderStatus: {
        instanceId: ProviderInstanceId.make("codex"),
        driver: ProviderDriverKind.make("codex"),
        displayName: "Codex",
      },
      environmentLabel: "Jun's MacBook Pro",
      connectionState: "connected",
      projectCwd: "/repo",
      contextUsage: { usedTokens: 84_000, maxTokens: 200_000 },
    });

    expect(snapshot).toEqual({
      providerModel: "Codex · gpt-5.5",
      machine: "Jun's MacBook Pro",
      workspace: "goat2_mobile_ui_m4 · /repo/wt",
      contextUsage: "42% used (84k / 200k tokens)",
    });
  });

  it("renders only for the active thread scope and dismisses cleanly when tapped", async () => {
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () =>
        root.render(createElement(ComposerStatusSheet, { scopeKey: "env-1:thread-a" })),
      );
      expect(container.textContent).toBe("");

      // Opening for a different thread must not appear on thread-a.
      await act(async () =>
        openMobileComposerStatusSheet("env-1:thread-b", {
          providerModel: "Claude · opus",
          machine: "Mac Studio",
          workspace: "main · /other",
          contextUsage: "No usage reported yet",
        }),
      );
      expect(container.textContent).toBe("");

      // Opening for thread-a renders all 4 status fields.
      await act(async () =>
        openMobileComposerStatusSheet("env-1:thread-a", {
          providerModel: "Codex · gpt-5.5",
          machine: "Jun's MacBook Pro",
          workspace: "goat2 · /repo",
          contextUsage: "42% used (84k / 200k tokens)",
        }),
      );
      expect(container.textContent).toContain("Session status");
      expect(container.textContent).toContain("Codex · gpt-5.5");
      expect(container.textContent).toContain("Jun's MacBook Pro");
      expect(container.textContent).toContain("goat2 · /repo");
      expect(container.textContent).toContain("42% used (84k / 200k tokens)");

      // Tapping dismiss closes the one-shot sheet.
      const dismissBtn = container.querySelector<HTMLButtonElement>(
        'button[aria-label="Dismiss status"]',
      );
      expect(dismissBtn).not.toBeNull();
      await act(async () => dismissBtn!.click());
      expect(container.textContent).toBe("");
    } finally {
      await act(async () => root.unmount());
    }
  });
});
