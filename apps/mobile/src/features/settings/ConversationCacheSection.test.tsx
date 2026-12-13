// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  inBuild: true,
  thisLaunch: "on" as "off" | "on",
  overrides: {} as Record<string, string>,
  set: vi.fn(),
}));

vi.mock("../../connection/conversation-cache", () => ({ conversationCacheInBuild: async () => mocks.inBuild }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (source: string) => source }));
vi.mock("../../perf/part12Flags", () => ({
  part12Launch: () => ({ flags: { "mobile.conversationCache": mocks.thisLaunch }, source: "defaults", trace: false }),
  part12FlagValues: () => ["off", "on"],
  // Cut R4: on without an override.
  part12DefaultFlagValue: () => "on",
  part12RecordFlags: (record: { overrides: Record<string, string> }) => ({
    "mobile.conversationCache": record.overrides["mobile.conversationCache"] ?? "on",
  }),
  readPart12Record: () => ({ overrides: { ...mocks.overrides }, killed: null, pendingLaunches: 0, trace: false }),
  setPart12FlagOverride: (name: string, value: string | null) => {
    mocks.set(name, value);
    if (value === null) delete mocks.overrides[name];
    else mocks.overrides[name] = value;
    return true;
  },
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: (props: { title?: string; footer?: string; children?: ReactNode }) => (
    <section aria-label={props.title}>
      {props.children}
      <p>{props.footer}</p>
    </section>
  ),
}));
vi.mock("./components/SettingsSwitchRow", () => ({
  SettingsSwitchRow: (props: {
    label: string;
    subtitle?: string;
    value: boolean | null;
    onValueChange: (value: boolean) => unknown;
  }) => (
    <button
      type="button"
      role="switch"
      aria-label={props.label}
      aria-checked={props.value === true}
      onClick={() => props.onValueChange(props.value !== true)}
    >
      {props.subtitle}
    </button>
  ),
}));

import { ConversationCacheSection } from "./ConversationCacheSection";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;

/** Renders and lets the build lookup settle. */
async function render() {
  await act(async () => {
    root.render(<ConversationCacheSection />);
  });
}

const toggle = () => container.querySelector<HTMLButtonElement>('[role="switch"]');

beforeEach(() => {
  mocks.inBuild = true;
  mocks.thisLaunch = "on";
  mocks.overrides = {};
  mocks.set.mockClear();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

describe("ConversationCacheSection", () => {
  it("renders nothing in a build without the native cache", async () => {
    mocks.inBuild = false;
    await render();
    expect(container.innerHTML).toBe("");
  });

  it("is on by default, turns off and back on for the next launch and says what this launch runs", async () => {
    await render();
    expect(toggle()?.getAttribute("aria-label")).toBe("Native conversation cache");
    expect(toggle()?.getAttribute("aria-checked")).toBe("true");
    expect(container.textContent).toContain("On for this launch.");

    act(() => toggle()?.click());
    expect(mocks.set).toHaveBeenLastCalledWith("mobile.conversationCache", "off");
    expect(toggle()?.getAttribute("aria-checked")).toBe("false");
    // The flag is frozen for this process: it applies at the next launch.
    expect(container.textContent).toContain("On for this launch.");

    // Back on is the default again, stored as no override.
    act(() => toggle()?.click());
    expect(mocks.set).toHaveBeenLastCalledWith("mobile.conversationCache", null);
    expect(toggle()?.getAttribute("aria-checked")).toBe("true");
  });

  it("shows a launch that runs without the cache after the person turned it off", async () => {
    mocks.thisLaunch = "off";
    mocks.overrides = { "mobile.conversationCache": "off" };
    await render();
    expect(toggle()?.getAttribute("aria-checked")).toBe("false");
    expect(container.textContent).toContain("Off for this launch.");
  });
});
