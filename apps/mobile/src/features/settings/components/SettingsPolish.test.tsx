// @vitest-environment jsdom
import { redactBotChannelSecrets } from "@goat2/client/bot-channels";
import { formatMessage } from "generaltranslation";
import { hashSource } from "generaltranslation/id";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import ko from "../../../i18n/translations/ko.json";
import { formatSettingsError } from "./settingsErrorCopy";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const motionState = vi.hoisted(() => ({
  reducedMotion: false,
  timingCalls: [] as Array<{ toValue: unknown; config: Record<string, unknown> }>,
  enteringProps: [] as unknown[],
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: (props: {
    readonly children?: ReactNode;
    readonly accessibilityLabel?: string;
    readonly accessibilityState?: { readonly busy?: boolean };
  }) => (
    <div
      aria-label={props.accessibilityLabel}
      aria-busy={props.accessibilityState?.busy ? "true" : undefined}
    >
      {props.children}
    </div>
  ),
}));

vi.mock("react-native-reanimated", () => {
  const makeBuilder = () => ({
    duration: () => makeBuilder(),
    delay: () => makeBuilder(),
    easing: () => makeBuilder(),
    reduceMotion: () => makeBuilder(),
    __mockFadeIn: true,
  });
  return {
    default: {
      View: (props: { readonly children?: ReactNode; readonly entering?: unknown }) => {
        motionState.enteringProps.push(props.entering);
        return <div data-entering={props.entering ? "animated" : "none"}>{props.children}</div>;
      },
    },
    Easing: { out: (fn: unknown) => fn, cubic: () => 0 },
    FadeIn: makeBuilder(),
    ReduceMotion: { System: "system" },
    useReducedMotion: () => motionState.reducedMotion,
    useAnimatedStyle: (factory: () => Record<string, unknown>) => factory(),
    withTiming: (toValue: unknown, config: Record<string, unknown>) => {
      motionState.timingCalls.push({ toValue, config });
      return toValue;
    },
  };
});

vi.mock("uniwind", () => ({
  useResolveClassNames: () => ({ backgroundColor: "#000000" }),
}));

vi.mock("../../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { readonly name: string }) => <span data-symbol={props.name} />,
}));

vi.mock("../../../components/ui/AppText", () => ({
  AppText: (props: {
    readonly children?: ReactNode;
    readonly accessibilityRole?: string;
  }) => <span role={props.accessibilityRole}>{props.children}</span>,
}));

vi.mock("../../../components/ui/Button", () => ({
  Button: (props: {
    readonly label: string;
    readonly onPress?: () => void;
    readonly disabled?: boolean;
  }) => (
    <button type="button" disabled={props.disabled} onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));

vi.mock("../../../components/ui/ListRowLayout", () => ({
  ListRowLayout: (props: {
    readonly label: string;
    readonly description?: string;
    readonly detail?: string;
    readonly accessory?: ReactNode;
  }) => (
    <div>
      <span>{props.label}</span>
      {props.description ? <span>{props.description}</span> : null}
      {props.detail ? <span>{props.detail}</span> : null}
      {props.accessory}
    </div>
  ),
}));

vi.mock("../../../components/ui/RowPressable", () => ({
  RowPressable: (props: {
    readonly children?: ReactNode;
    readonly onPress?: () => void;
    readonly disabled?: boolean;
    readonly accessibilityLabel?: string;
    readonly accessibilityState?: { readonly expanded?: boolean; readonly disabled?: boolean };
  }) => (
    <button
      type="button"
      aria-label={props.accessibilityLabel}
      aria-expanded={props.accessibilityState?.expanded}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));

import { SettingsDisclosure, SettingsSectionEntrance } from "./SettingsMotion";
import {
  SettingsEmptySection,
  SettingsErrorNotice,
  SettingsSkeletonSection,
  SettingsStatusPill,
} from "./SettingsStates";
import { botChannelModeLabel, botChannelStatusLabel } from "../mobileBotChannels";
import { mobileSlackErrorText } from "../mobileSlackChannel";
import { providerSetupLabel, providerSetupPrompt } from "../provider-accounts-selection";
import {
  formatNextScheduledTaskRun,
  formatScheduledTaskInterval,
  localizedDayLabel,
  repeatLabel,
} from "../scheduledTaskPresentation";

const koCatalog = ko as Record<string, string>;
const translateKo = (source: string, vars?: Record<string, unknown>) => {
  const entry = koCatalog[hashSource({ source, dataFormat: "ICU" })];
  if (!entry) return `[missing: ${source}]`;
  return vars
    ? formatMessage(entry, { locales: "ko", variables: vars as Record<string, string | number> })
    : entry;
};

let container: HTMLDivElement | null = null;
let root: ReturnType<typeof createRoot> | null = null;

function mount(node: ReactNode) {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root?.render(node);
  });
  return container;
}

afterEach(() => {
  act(() => {
    root?.unmount();
  });
  root = null;
  container?.remove();
  container = null;
  motionState.reducedMotion = false;
  motionState.timingCalls = [];
  motionState.enteringProps = [];
});

describe("formatSettingsError", () => {
  it("preserves clean host and domain error messages verbatim", () => {
    expect(
      formatSettingsError("This computer refused the change.", "Could not update memory settings."),
    ).toBe("This computer refused the change.");
    expect(
      formatSettingsError(
        new Error("Install Accessibility permission in System Settings."),
        "Could not check Computer Use.",
      ),
    ).toBe("Install Accessibility permission in System Settings.");
  });

  it("sanitizes raw JS, transport, malformed-host, HTML, and object dumps to the fallback", () => {
    const fallback = "Could not load settings.";
    for (const raw of [
      "TypeError: Cannot read properties of undefined (reading 'id')",
      "SyntaxError: JSON Parse error: Unexpected EOF",
      "ECONNREFUSED 127.0.0.1:4193",
      "Malformed account status response from host.",
      "<!doctype html><html><body>502 Bad Gateway</body></html>",
      "[object Object]",
      "   ",
    ]) {
      expect(formatSettingsError(raw, fallback)).toBe(fallback);
    }
  });

  it("strips trailing stack trace frames while preserving the leading human message", () => {
    expect(
      formatSettingsError(
        "The host is busy.\n    at dispatch (host.js:42:11)\n    at run (index.js:10:5)",
        "Could not save.",
      ),
    ).toBe("The host is busy.");
  });

  it("composes cleanly with bot channel secret redaction", () => {
    const leaked = "Telegram error for token 123456789:AABBCCDDEEFFGGHHIIJJKKLLMMNNOOPP";
    const safe = formatSettingsError(redactBotChannelSecrets(leaked), "Could not save channel.");
    expect(safe).not.toContain("AABBCCDDEEFFGGHHIIJJKKLLMMNNOOPP");
    expect(safe).toContain("[redacted]");
  });
});

describe("SettingsDisclosure and SettingsSectionEntrance", () => {
  it("keeps collapsed content unmounted and toggles expanded accessibility state", () => {
    const onToggle = vi.fn();
    const el = mount(
      <SettingsDisclosure
        collapsedLabel="Show sync details"
        expandedLabel="Hide sync details"
        expanded={false}
        onToggle={onToggle}
      >
        <span>Secret panel body</span>
      </SettingsDisclosure>,
    );

    const button = el.querySelector("button");
    expect(button?.textContent).toContain("Show sync details");
    expect(button?.getAttribute("aria-expanded")).toBe("false");
    expect(el.textContent).not.toContain("Secret panel body");

    act(() => {
      button?.click();
    });
    expect(onToggle).toHaveBeenCalledTimes(1);

    act(() => {
      root?.render(
        <SettingsDisclosure
          collapsedLabel="Show sync details"
          expandedLabel="Hide sync details"
          expanded
          onToggle={onToggle}
        >
          <span>Secret panel body</span>
        </SettingsDisclosure>,
      );
    });
    expect(el.querySelector("button")?.textContent).toContain("Hide sync details");
    expect(el.querySelector("button")?.getAttribute("aria-expanded")).toBe("true");
    expect(el.textContent).toContain("Secret panel body");
    expect(motionState.timingCalls.at(-1)).toMatchObject({
      toValue: "90deg",
      config: { duration: 150 },
    });
  });

  it("honors useReducedMotion() with 0ms chevron timing and keeps SettingsSectionEntrance opt-in", () => {
    // Opt-in check: omitting `enabled` must not wrap children in an entering Reanimated.View.
    mount(
      <SettingsSectionEntrance>
        <span>Static section</span>
      </SettingsSectionEntrance>,
    );
    expect(motionState.enteringProps).toEqual([]);

    motionState.reducedMotion = true;
    const el = mount(
      <SettingsSectionEntrance enabled>
        <SettingsDisclosure label="Details" expanded onToggle={() => {}}>
          <span>Visible detail</span>
        </SettingsDisclosure>
      </SettingsSectionEntrance>,
    );

    expect(el.textContent).toContain("Visible detail");
    expect(motionState.timingCalls.at(-1)).toMatchObject({
      toValue: "90deg",
      config: { duration: 0 },
    });
    expect(motionState.enteringProps.every((entry) => entry === undefined)).toBe(true);
  });
});

describe("SettingsStates and SettingsStatusPill", () => {
  it("renders skeleton, empty CTA, recoverable error retry, and status pill cleanly", () => {
    const onAction = vi.fn();
    const onRetry = vi.fn();
    const el = mount(
      <div>
        <SettingsSkeletonSection title="Account" label="Loading account details" rows={2} />
        <SettingsEmptySection
          title="No connected machines"
          detail="Pair a Mac or Linux host to configure settings."
          actionLabel="Pair a machine"
          onAction={onAction}
        />
        <SettingsErrorNotice
          message="Could not refresh sessions."
          retryLabel="Try again"
          onRetry={onRetry}
        />
        <SettingsStatusPill label="Up to date" tone="emphasis" />
      </div>,
    );

    expect(el.querySelector('[aria-busy="true"]')?.getAttribute("aria-label")).toBe(
      "Loading account details",
    );
    expect(el.querySelector('[role="alert"]')?.textContent).toBe("Could not refresh sessions.");
    expect(el.textContent).toContain("Up to date");

    const buttons = [...el.querySelectorAll("button")];
    act(() => {
      buttons.find((b) => b.textContent === "Pair a machine")?.click();
      buttons.find((b) => b.textContent === "Try again")?.click();
    });
    expect(onAction).toHaveBeenCalledTimes(1);
    expect(onRetry).toHaveBeenCalledTimes(1);
  });
});

describe("Korean localization coverage for polished settings helpers", () => {
  it("localizes scheduled task, provider setup, and bot channel helpers with zero missing keys", () => {
    const outputs = [
      formatScheduledTaskInterval(60_000, translateKo),
      formatNextScheduledTaskRun(
        new Date("2026-12-15T10:30:00Z").toISOString(),
        new Date("2026-12-14T10:30:00Z").getTime(),
        translateKo,
        "ko",
      ),
      localizedDayLabel(1, translateKo),
      repeatLabel([1, 3, 5], translateKo),
      providerSetupLabel({ driver: "codex" }),
      providerSetupPrompt({ foundLabel: null, requestedLabel: "Claude" }, translateKo),
      providerSetupPrompt({ foundLabel: null, requestedLabel: null }, translateKo),
      botChannelModeLabel("oauthManaged", translateKo),
      botChannelStatusLabel("connected", translateKo),
      mobileSlackErrorText("token_revoked", translateKo),
    ];

    for (const text of outputs) {
      expect(text).toBeTruthy();
      expect(text).not.toContain("[missing:");
      expect(text).not.toMatch(/제공업체|공급자|포크/);
    }
  });
});
