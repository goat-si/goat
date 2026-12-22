import { attachTestSocket } from "../goat-bot/proactiveSocket.test-support";
import { DEFAULT_PROACTIVE_BOT_SETTINGS } from "@goat2/client";
import type { EnvironmentId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const socketMock = vi.hoisted(() => ({
  sent: [] as Array<Record<string, unknown>>,
}));

vi.mock("../../lib/uuid", () => {
  let id = 0;
  return { uuidv4: () => `req-${++id}` };
});
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({ children, accessibilityRole }: { children?: ReactNode; accessibilityRole?: string }) => (
    <span role={accessibilityRole}>{children}</span>
  ),
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
  }) => (
    <button type="button" aria-label={accessibilityLabel} disabled={disabled} onClick={onPress}>
      {children}
    </button>
  ),
  TextInput: ({
    value,
    onChangeText,
    accessibilityLabel,
    editable,
    secureTextEntry,
  }: {
    value?: string;
    onChangeText?: (text: string) => void;
    accessibilityLabel?: string;
    editable?: boolean;
    secureTextEntry?: boolean;
  }) => (
    <input
      type={secureTextEntry ? "password" : "text"}
      aria-label={accessibilityLabel}
      value={value ?? ""}
      readOnly={editable === false}
      onChange={(e) => onChangeText?.(e.currentTarget.value)}
    />
  ),
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({ title, children }: { title?: string; children?: ReactNode }) => (
    <section aria-label={title}>{children}</section>
  ),
}));
vi.mock("./components/SettingsSwitchRow", () => ({
  SettingsSwitchRow: ({
    label,
    value,
    disabled,
    onValueChange,
  }: {
    label: string;
    value: boolean;
    disabled?: boolean;
    onValueChange: (next: boolean) => void;
  }) => (
    <input
      type="checkbox"
      role="switch"
      aria-label={label}
      checked={value}
      disabled={disabled}
      onChange={(e) => onValueChange(e.currentTarget.checked)}
    />
  ),
}));
vi.mock("./components/SettingsChoiceRow", () => ({
  SettingsChoiceRow: ({
    label,
    selected,
    disabled,
    onPress,
  }: {
    label: string;
    selected: boolean;
    disabled?: boolean;
    onPress: () => void;
  }) => (
    <button
      type="button"
      data-choice-row
      aria-label={label}
      aria-pressed={selected}
      disabled={disabled}
      onClick={onPress}
    >
      {label}
    </button>
  ),
}));
vi.mock("./components/SettingsRow", () => ({
  SettingsRow: ({
    label,
    value,
    disabled,
    onPress,
  }: {
    label: string;
    value?: string;
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-settings-row
      aria-label={[label, value].filter(Boolean).join(", ")}
      disabled={disabled}
      onClick={onPress}
    >
      {label}
    </button>
  ),
}));

import {
  resetProactiveClientForTests,
  type ProactiveBotSettings,
} from "../goat-bot/proactiveClient";
import { MobileProactiveBotSection } from "./MobileProactiveBotSection";

const ENV_ID = "env-settings-test" as EnvironmentId;

function setupConnectedSocket(initialSettings: ProactiveBotSettings | null) {
  const listeners = new Map<string, Set<(event: { type: string; data?: string }) => void>>();
  const socket = {
    readyState: 1,
    addEventListener(type: string, cb: (event: { type: string; data?: string }) => void) {
      let set = listeners.get(type);
      if (!set) {
        set = new Set();
        listeners.set(type, set);
      }
      set.add(cb);
    },
    removeEventListener(type: string, cb: (event: { type: string; data?: string }) => void) {
      listeners.get(type)?.delete(cb);
    },
    send(raw: string) {
      const parsed = JSON.parse(raw) as Record<string, unknown>;
      socketMock.sent.push(parsed);
      const action = (parsed.action as { action?: string } | undefined)?.action;
      let proactivePayload: Record<string, unknown> = {};
      if (action === "list_audit") {
        proactivePayload = {
          audit: [
            {
              id: 1,
              botId: "goat",
              runKind: "morning_briefing",
              triggerKind: "schedule",
              outcome: "nothing_to_do",
              tokenCostEst: 0,
              sources: ["threads", "github"],
              detail: "All caught up",
              createdAtMs: 1_765_000_000_000,
            },
          ],
        };
      } else if (action === "run_now") {
        proactivePayload = {
          runOutcome: "surfaced",
          message: "Briefing delivered.",
        };
      } else if (action === "update_discord_token") {
        const token = (parsed.action as { token?: string }).token;
        proactivePayload = {
          status: {
            enabled: true,
            paused: false,
            unreadBriefings: 0,
            pendingDrafts: 0,
            dailyTokensUsed: 0,
            dailyTokenBudget: 50_000,
            discordTokenConfigured: Boolean(token),
          },
          message: token
            ? "Discord passive bot token saved."
            : "Discord passive bot token cleared.",
        };
      }
      const payload = JSON.stringify({
        type: "command_result",
        reqId: parsed.reqId,
        ok: true,
        value: parsed.type === "proactive_action" ? { proactive: proactivePayload } : {},
      });
      queueMicrotask(() => {
        for (const cb of listeners.get("message") ?? []) {
          cb({ type: "message", data: payload });
        }
      });
    },
    close() {},
    emit(frame: unknown) {
      const payload = JSON.stringify(frame);
      for (const cb of listeners.get("message") ?? []) {
        cb({ type: "message", data: payload });
      }
    },
  };
  const session = attachTestSocket(socket as never, ENV_ID);
  session.apply(["orchestration:read", "orchestration:operate", "settings:write"]);
  if (initialSettings) {
    socket.emit({
      type: "settings",
      subId: "sub-settings",
      settings: { proactiveBot: initialSettings },
    });
  }
  return socket;
}

describe("MobileProactiveBotSection", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    socketMock.sent.length = 0;
    container = document.createElement("div");
    document.body.append(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    resetProactiveClientForTests();
  });

  async function renderSection() {
    await act(async () => {
      root.render(
        <MobileProactiveBotSection environmentId={ENV_ID} computer="Studio" connected canWrite />,
      );
    });
  }

  const toggle = (label: string) =>
    container.querySelector<HTMLInputElement>(`input[role="switch"][aria-label="${label}"]`);
  const settingsWrites = () => socketMock.sent.filter((frame) => frame.type === "update_settings");

  it("shows nothing as on and saves nothing before the computer's settings arrive", async () => {
    const socket = setupConnectedSocket(null);
    await renderSection();

    for (const label of ["Enable Proactive Bot", "Threads", "GitHub"]) {
      expect(toggle(label)?.checked).toBe(false);
      expect(toggle(label)?.disabled).toBe(true);
    }
    await act(async () => {
      toggle("Enable Proactive Bot")?.click();
    });
    expect(settingsWrites()).toHaveLength(0);

    // A settings frame without Proactive Bot settings is not a reading either.
    await act(async () => {
      socket.emit({ type: "settings", subId: "sub-settings", settings: {} });
    });
    expect(toggle("Enable Proactive Bot")?.disabled).toBe(true);

    await act(async () => {
      socket.emit({
        type: "settings",
        subId: "sub-settings",
        settings: { proactiveBot: { ...DEFAULT_PROACTIVE_BOT_SETTINGS, enabled: true } },
      });
    });
    expect(toggle("Enable Proactive Bot")?.checked).toBe(true);
    expect(toggle("Enable Proactive Bot")?.disabled).toBe(false);
  });

  it.each(["card_only", "chat_and_card", "a_later_mode"])(
    "keeps the delivery mode %s when saving",
    async (deliveryMode) => {
      const settings = { ...DEFAULT_PROACTIVE_BOT_SETTINGS, enabled: true, deliveryMode };
      setupConnectedSocket(settings);
      await renderSection();

      await act(async () => {
        toggle("Threads")?.click();
      });

      expect(settingsWrites()).toHaveLength(1);
      expect(settingsWrites()[0]?.proactiveBot).toMatchObject({ deliveryMode });
    },
  );

  it("wires reverse controls, Discord token save/clear, unmute, Run briefing now, and audit log", async () => {
    setupConnectedSocket({
      ...DEFAULT_PROACTIVE_BOT_SETTINGS,
      enabled: true,
      mutedRepos: ["org/noisy-repo"],
    });

    await act(async () => {
      root.render(
        <MobileProactiveBotSection
          environmentId={ENV_ID}
          computer="Studio"
          connected
          canWrite
        />,
      );
    });

    // Audit log hydrated on mount
    expect(container.textContent).toContain("No new activity");
    expect(container.textContent).toContain("All caught up");

    // Proactivity level switch
    const proactiveChoice = container.querySelector<HTMLButtonElement>(
      'button[data-choice-row][aria-label="Proactive"]',
    );
    await act(async () => {
      proactiveChoice?.click();
    });
    expect(
      socketMock.sent.some(
        (frame) =>
          frame.type === "update_settings" &&
          (frame.proactiveBot as ProactiveBotSettings).proactivityLevel === "proactive",
      ),
    ).toBe(true);

    // Invalid time validation
    const timeInput = container.querySelector<HTMLInputElement>(
      'input[aria-label="Morning briefing time"]',
    );
    expect(timeInput).not.toBeNull();
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(timeInput, "99:99");
      timeInput?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const saveTimeBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Save briefing time"]',
    );
    await act(async () => {
      saveTimeBtn?.click();
    });
    expect(container.textContent).toContain("Enter time as HH:MM in 24-hour format");

    // Save Discord write-only token and then clear it
    const tokenInput = container.querySelector<HTMLInputElement>(
      'input[aria-label="Discord passive bot token"]',
    );
    expect(tokenInput?.type).toBe("password");
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(tokenInput, "discord-secret-token");
      tokenInput?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const saveTokenBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Save Discord token"]',
    );
    await act(async () => {
      saveTokenBtn?.click();
    });
    expect(
      socketMock.sent.some(
        (frame) =>
          (frame.action as { action?: string; token?: string } | undefined)?.action ===
            "update_discord_token" &&
          (frame.action as { token?: string }).token === "discord-secret-token",
      ),
    ).toBe(true);

    const clearTokenBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Clear Discord token"]',
    );
    await act(async () => {
      clearTokenBtn?.click();
    });
    expect(
      socketMock.sent.some(
        (frame) =>
          (frame.action as { action?: string; token?: string } | undefined)?.action ===
            "update_discord_token" &&
          (frame.action as { token?: string }).token === undefined,
      ),
    ).toBe(true);

    // Unmute muted repo
    const unmuteBtn = container.querySelector<HTMLButtonElement>(
      'button[data-settings-row][aria-label="org/noisy-repo, Unmute"]',
    );
    await act(async () => {
      unmuteBtn?.click();
    });
    expect(
      socketMock.sent.some(
        (frame) =>
          (frame.action as { action?: string; sourceId?: string; muted?: boolean } | undefined)
            ?.action === "mute_source" &&
          (frame.action as { sourceId?: string }).sourceId === "org/noisy-repo" &&
          (frame.action as { muted?: boolean }).muted === false,
      ),
    ).toBe(true);

    // Run briefing now
    const runNowBtn = container.querySelector<HTMLButtonElement>(
      'button[data-settings-row][aria-label^="Run briefing now"]',
    );
    expect(runNowBtn).not.toBeNull();
    await act(async () => {
      runNowBtn?.click();
    });
    expect(
      socketMock.sent.some(
        (frame) => (frame.action as { action?: string } | undefined)?.action === "run_now",
      ),
    ).toBe(true);
    expect(runNowBtn?.getAttribute("aria-label")).toContain("Briefing delivered.");
  });
});
