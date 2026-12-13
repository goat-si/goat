// @vitest-environment jsdom
import { formatMessage } from "generaltranslation";
import { hashSource } from "generaltranslation/id";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import ko from "../../i18n/translations/ko.json";

const env = vi.hoisted(() => ({
  locale: "en" as "en" | "ko",
  availability: { threadFeed: true, botFeed: true, conversationCache: true as boolean | null, clientCore: true as boolean | null },
  confirms: [] as Array<{ title: string; confirmText: string; onConfirm: () => void }>,
}));

vi.mock("react-native", () => ({
  AppState: { currentState: "active", addEventListener: () => ({ remove: () => {} }) },
  Platform: { OS: "ios" },
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("../../i18n/safeGT", () => {
  // English, or every string looked up in the Korean catalog (a missing one comes back marked).
  const translate = (source: string, vars?: Record<string, unknown>) => {
    if (env.locale === "en") return source;
    const translated = (ko as Record<string, string>)[hashSource({ source, dataFormat: "ICU" })];
    if (!translated) return "[missing: " + source + "]";
    return vars ? formatMessage(translated, { locales: "ko", variables: vars as Record<string, string> }) : translated;
  };
  return { useSafeGT: () => translate };
});
vi.mock("./labs/labsAvailability", () => ({ useLabsAvailability: () => ({ ...env.availability }) }));
vi.mock("../../connection/conversation-cache", () => ({
  conversationCacheInBuild: async () => env.availability.conversationCache === true,
}));
vi.mock("../../components/ui/Dialog", () => ({
  confirm: (request: { title: string; confirmText: string; onConfirm: () => void }) => env.confirms.push(request),
}));
vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: (props: { title: string; children?: ReactNode }) => (
    <>
      <h1>{props.title}</h1>
      {props.children}
    </>
  ),
}));
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: (props: { children?: ReactNode }) => <main>{props.children}</main>,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <p>{props.children}</p>,
}));
vi.mock("../../components/ui/Notice", () => ({
  Notice: (props: { message: string; tone?: string }) => (
    <p role="status" data-tone={props.tone ?? "default"}>
      {props.message}
    </p>
  ),
}));
vi.mock("../../components/ui/ListRowLayout", () => ({
  ListRowLayout: (props: { label: string; description?: string; disabled?: boolean }) => (
    <div role="listitem" aria-label={props.label} aria-disabled={props.disabled === true}>
      {props.description}
    </div>
  ),
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: (props: { title?: string; footer?: string; children?: ReactNode }) => (
    <section aria-label={props.title}>
      {props.title ? <h2>{props.title}</h2> : null}
      {props.children}
      {props.footer ? <footer>{props.footer}</footer> : null}
    </section>
  ),
}));
vi.mock("./components/SettingsSwitchRow", () => ({
  SettingsSwitchRow: (props: {
    label: string;
    subtitle?: string;
    value: boolean | null;
    disabled?: boolean;
    onValueChange: (value: boolean) => unknown;
  }) => (
    <button
      type="button"
      role="switch"
      aria-label={props.label}
      aria-checked={props.value === true}
      disabled={props.disabled}
      onClick={() => props.onValueChange(props.value !== true)}
    >
      {props.subtitle}
    </button>
  ),
}));
vi.mock("./components/SettingsActionRow", () => ({
  SettingsActionRow: (props: { label: string; disabled?: boolean; onPress: () => void }) => (
    <button type="button" aria-label={props.label} disabled={props.disabled} onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const SAFE = {
  "mobile.clientCore": "rn",
  "mobile.feedThread": "rn",
  "mobile.feedBot": "rn",
  "mobile.conversationCache": "off",
} as const;
/** Part 12 Cut R4: what a launch with no override runs. */
const DEFAULTS = {
  "mobile.clientCore": "rust",
  "mobile.feedThread": "native",
  "mobile.feedBot": "native",
  "mobile.conversationCache": "on",
} as const;
type Source = "defaults" | "overrides" | "manual" | "crash-loop" | "storage-error";
const globals = globalThis as { __GOAT_PART12_LAUNCH__?: unknown };

let container: HTMLDivElement;
let root: Root;

/**
 * Fresh modules (labsRecord remembers a lift for the process), the real Part 12 record on a memory KV, and this
 * launch's flags and source as given: a killed, crash-loop or storage-error launch runs the safe values, any other the
 * Cut R4 defaults.
 */
async function setup(
  options: { readonly launch?: Partial<Record<keyof typeof SAFE, string>>; readonly source?: Source } = {},
) {
  vi.resetModules();
  const store = await import("../../persistence/hot-shell-store");
  const backend = store.createMemoryKvBackend();
  store.resetHotShellStoreForTests(backend);
  const source = options.source ?? "defaults";
  const base = source === "defaults" || source === "overrides" ? DEFAULTS : SAFE;
  globals.__GOAT_PART12_LAUNCH__ = { flags: { ...base, ...options.launch }, source, trace: false };
  const flags = await import("../../perf/part12Flags");
  const { SettingsLabsRouteScreen } = await import("./SettingsLabsRouteScreen");
  const { ConversationCacheSection } = await import("./ConversationCacheSection");
  return { store, backend, flags, SettingsLabsRouteScreen, ConversationCacheSection };
}

async function render(node: ReactNode) {
  await act(async () => {
    root.render(node);
  });
}

const switchFor = (label: string, scope: ParentNode = container) =>
  scope.querySelector<HTMLButtonElement>('[role="switch"][aria-label="' + label + '"]');
const rowFor = (label: string) => container.querySelector<HTMLElement>('[role="listitem"][aria-label="' + label + '"]');
const button = (label: string) => container.querySelector<HTMLButtonElement>('button[aria-label="' + label + '"]');
const notices = () => [...container.querySelectorAll('[role="status"]')].map((node) => node.textContent);
const section = (title: string) => container.querySelector<HTMLElement>('section[aria-label="' + title + '"]');

beforeEach(() => {
  env.locale = "en";
  env.availability = { threadFeed: true, botFeed: true, conversationCache: true, clientCore: true };
  env.confirms = [];
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  delete globals.__GOAT_PART12_LAUNCH__;
});

describe("Settings -> Labs", () => {
  it("runs every Labs feature by default (Cut R4) and turns each off and back on for the next launch", async () => {
    const { backend, flags, SettingsLabsRouteScreen } = await setup();
    await render(<SettingsLabsRouteScreen />);

    for (const label of ["Native thread feed", "Native GOAT Bot feed", "Rust client core", "Native conversation cache"]) {
      expect(switchFor(label)!.getAttribute("aria-checked")).toBe("true");
      expect(switchFor(label)!.textContent).toContain("Active now.");
    }
    expect(button("Reset all Labs features")!.disabled).toBe(true);

    const thread = () => switchFor("Native thread feed")!;
    const bot = () => switchFor("Native GOAT Bot feed")!;
    act(() => thread().click());
    expect(flags.readPart12Record().overrides["mobile.feedThread"]).toBe("rn");
    expect(thread().getAttribute("aria-checked")).toBe("false");
    expect(thread().textContent).toContain("Turns off on next launch.");
    expect(button("Reset all Labs features")!.disabled).toBe(false);

    // Back on: the default again, stored as no override.
    act(() => thread().click());
    expect(flags.readPart12Record().overrides["mobile.feedThread"]).toBeUndefined();
    expect(thread().textContent).toContain("Active now.");

    act(() => bot().click());
    expect(flags.readPart12Record().overrides["mobile.feedBot"]).toBe("rn");
    expect(bot().textContent).toContain("Turns off on next launch.");

    // The next launch reads exactly what the page wrote.
    const next = flags.loadPart12Launch(backend, null);
    expect(next.source).toBe("overrides");
    expect(next.flags).toEqual({ ...DEFAULTS, "mobile.feedBot": "rn" });
  });

  it("offers no switch for what this build cannot run, and lists the built-in improvements without one", async () => {
    env.availability = { threadFeed: false, botFeed: true, conversationCache: false, clientCore: false };
    const { SettingsLabsRouteScreen } = await setup();
    await render(<SettingsLabsRouteScreen />);

    for (const label of ["Native thread feed", "Rust client core", "Native conversation cache"]) {
      expect(switchFor(label)).toBeNull();
      expect(rowFor(label)?.getAttribute("aria-disabled")).toBe("true");
      expect(rowFor(label)?.textContent).toContain("Not included in this build.");
    }
    expect(switchFor("Native GOAT Bot feed")).not.toBeNull();
    const included = section("Included for everyone")!;
    expect(included.querySelectorAll('[role="switch"]')).toHaveLength(0);
    expect([...included.querySelectorAll('[role="listitem"]')].map((row) => row.getAttribute("aria-label"))).toEqual([
      "Fast workspace navigation",
      "Conversation preparation",
      "Steady GOAT Bot timeline",
      "Incremental subagent lists",
    ]);
  });

  it("exposes an interactive Rust client core switch when GoatPenRs is linked", async () => {
    env.availability = { threadFeed: true, botFeed: true, conversationCache: true, clientCore: true };
    const { backend, flags, SettingsLabsRouteScreen } = await setup();
    await render(<SettingsLabsRouteScreen />);

    const core = () => switchFor("Rust client core")!;
    expect(core()).not.toBeNull();
    expect(core().getAttribute("aria-checked")).toBe("true");
    expect(core().textContent).toContain("Active now.");

    act(() => core().click());
    expect(flags.readPart12Record().overrides["mobile.clientCore"]).toBe("rn");
    expect(core().getAttribute("aria-checked")).toBe("false");
    expect(core().textContent).toContain("Turns off on next launch.");
    expect(flags.loadPart12Launch(backend, null).flags["mobile.clientCore"]).toBe("rn");

    act(() => core().click());
    expect(flags.readPart12Record().overrides["mobile.clientCore"]).toBeUndefined();
    expect(core().textContent).toContain("Active now.");
    expect(flags.loadPart12Launch(backend, null).flags["mobile.clientCore"]).toBe("rust");
  });

  it("explains a crash-loop kill, keeps the choices, and turns them back on from the next launch", async () => {
    const { backend, flags, SettingsLabsRouteScreen } = await setup({ source: "crash-loop" });
    flags.setPart12FlagOverride("mobile.feedThread", "native");
    backend.setStringSync(
      "goat.mobile.part12.v1",
      JSON.stringify({ ...flags.readPart12Record(), killed: "crash-loop", pendingLaunches: 0 }),
    );
    await render(<SettingsLabsRouteScreen />);

    expect(section("Labs features were turned off")).not.toBeNull();
    expect(switchFor("Native thread feed")!.getAttribute("aria-checked")).toBe("true");
    expect(switchFor("Native thread feed")!.disabled).toBe(true);

    act(() => button("Turn back on")!.click());
    expect(flags.readPart12Record()).toMatchObject({ killed: null, pendingLaunches: 0 });
    expect(section("Labs features were turned off")).toBeNull();
    expect(notices()).toContain("Labs features turn back on the next time GOAT starts.");
    expect(switchFor("Native thread feed")!.disabled).toBe(false);
    expect(switchFor("Native thread feed")!.textContent).toContain("Applies on next launch.");
    expect(flags.loadPart12Launch(backend, null).flags["mobile.feedThread"]).toBe("native");
  });

  it("keeps the crash notice when the guard could not save its kill", async () => {
    const { backend, flags, SettingsLabsRouteScreen } = await setup({ source: "crash-loop" });
    flags.setPart12FlagOverride("mobile.feedBot", "native");
    // The guard's kill write failed: the record is not killed but still holds the streak of unhealthy launches.
    backend.setStringSync("goat.mobile.part12.v1", JSON.stringify({ ...flags.readPart12Record(), pendingLaunches: 2 }));
    await render(<SettingsLabsRouteScreen />);
    expect(section("Labs features were turned off")).not.toBeNull();
    // The next launch trips the guard again, so the row does not promise the feature back and stays locked.
    expect(switchFor("Native GOAT Bot feed")!.disabled).toBe(true);
    expect(switchFor("Native GOAT Bot feed")!.textContent).not.toContain("Applies on next launch.");

    act(() => button("Turn back on")!.click());
    expect(flags.readPart12Record()).toMatchObject({ killed: null, pendingLaunches: 0 });
    expect(notices()).toContain("Labs features turn back on the next time GOAT starts.");
    expect(switchFor("Native GOAT Bot feed")!.disabled).toBe(false);
    expect(switchFor("Native GOAT Bot feed")!.textContent).toContain("Applies on next launch.");

    // The Cut R4 defaults come back too; turning every feature off leaves nothing to come back.
    for (const label of ["Native GOAT Bot feed", "Native thread feed", "Rust client core"]) {
      expect(notices()).toContain("Labs features turn back on the next time GOAT starts.");
      act(() => switchFor(label)!.click());
    }
    act(() => switchFor("Native conversation cache")!.click());
    expect(notices()).toEqual([]);
  });

  it("shows a manual kill as paused, and a launch that could not count itself as off until the next start", async () => {
    const paused = await setup({ launch: { "mobile.feedThread": "native" }, source: "overrides" });
    paused.flags.setPart12FlagOverride("mobile.feedThread", "native");
    paused.flags.killPart12Flags();
    await render(<paused.SettingsLabsRouteScreen />);
    expect(section("Labs features are paused")).not.toBeNull();
    expect(switchFor("Native thread feed")!.textContent).toContain("Turns off on next launch.");
    act(() => root.unmount());

    root = createRoot(container);
    const storage = await setup({ source: "storage-error" });
    await render(<storage.SettingsLabsRouteScreen />);
    expect(notices()).toContain(
      "GOAT could not update its Labs settings when it started, so Labs features are off until the next start.",
    );
    // The record still reads, so the switches still work (on by default, so the first press turns it off).
    expect(switchFor("Native GOAT Bot feed")!.textContent).toContain("Applies on next launch.");
    act(() => switchFor("Native GOAT Bot feed")!.click());
    expect(storage.flags.readPart12Record().overrides["mobile.feedBot"]).toBe("rn");
  });

  it("locks the switches when the record cannot be read, and reports a write that fails", async () => {
    const { store, SettingsLabsRouteScreen } = await setup();
    store.resetHotShellStoreForTests({
      getStringSync: () => {
        throw new Error("SQLITE_IOERR");
      },
      setStringSync: () => {
        throw new Error("SQLITE_IOERR");
      },
    } as unknown as Parameters<typeof store.resetHotShellStoreForTests>[0]);
    await render(<SettingsLabsRouteScreen />);
    expect(notices()).toContain("Labs settings could not be read on this phone. Try again after restarting GOAT.");
    expect(switchFor("Native thread feed")!.disabled).toBe(true);
    expect(button("Reset all Labs features")!.disabled).toBe(true);
    act(() => root.unmount());

    root = createRoot(container);
    const readOnly = await setup();
    const memory = readOnly.store.createMemoryKvBackend();
    readOnly.store.resetHotShellStoreForTests({
      getStringSync: (key: string) => memory.getStringSync(key),
      setStringSync: () => {
        throw new Error("SQLITE_FULL");
      },
    } as unknown as Parameters<typeof readOnly.store.resetHotShellStoreForTests>[0]);
    await render(<readOnly.SettingsLabsRouteScreen />);
    act(() => switchFor("Native thread feed")!.click());
    expect(notices()).toContain("Labs settings could not be saved. Try again.");
    expect(switchFor("Native thread feed")!.getAttribute("aria-checked")).toBe("true");
  });

  it("resets every Labs feature to its default after a confirmation, the kill and the streak included", async () => {
    const { backend, flags, SettingsLabsRouteScreen } = await setup({ source: "crash-loop" });
    await render(<SettingsLabsRouteScreen />);
    // Nothing chosen and nothing killed: nothing to reset.
    expect(button("Reset all Labs features")!.disabled).toBe(true);
    act(() => root.unmount());

    root = createRoot(container);
    flags.setPart12FlagOverride("mobile.feedThread", "rn");
    flags.setPart12FlagOverride("mobile.conversationCache", "off");
    flags.setPart12TraceAtLaunch(true);
    backend.setStringSync(
      "goat.mobile.part12.v1",
      JSON.stringify({ ...flags.readPart12Record(), killed: "crash-loop", pendingLaunches: 2 }),
    );
    await render(<SettingsLabsRouteScreen />);
    act(() => button("Reset all Labs features")!.click());
    expect(env.confirms).toHaveLength(1);
    expect(env.confirms[0]).toMatchObject({
      title: "Reset all Labs features?",
      message: "Every Labs feature goes back to its default the next time GOAT starts.",
      confirmText: "Reset",
    });
    expect(flags.readPart12Record().overrides).not.toEqual({});

    act(() => env.confirms[0]!.onConfirm());
    expect(flags.readPart12Record()).toEqual({ overrides: {}, killed: null, pendingLaunches: 0, trace: true });
    expect(section("Labs features were turned off")).toBeNull();
    expect(notices()).toEqual([]);
    // This launch ran safe values; every default comes back at the next one.
    expect(switchFor("Native thread feed")!.getAttribute("aria-checked")).toBe("true");
    expect(switchFor("Native thread feed")!.textContent).toContain("Applies on next launch.");
    expect(switchFor("Native conversation cache")!.getAttribute("aria-checked")).toBe("true");
    expect(button("Reset all Labs features")!.disabled).toBe(true);
  });

  it("keeps the Storage page's conversation cache switch and the Labs switch in step", async () => {
    const { flags, SettingsLabsRouteScreen, ConversationCacheSection } = await setup();
    await render(
      <>
        <div id="labs">
          <SettingsLabsRouteScreen />
        </div>
        <div id="storage">
          <ConversationCacheSection />
        </div>
      </>,
    );
    const labs = container.querySelector("#labs")!;
    const storage = container.querySelector("#storage")!;
    const cache = (scope: ParentNode) => switchFor("Native conversation cache", scope)!;

    expect(cache(labs).getAttribute("aria-checked")).toBe("true");
    expect(cache(storage).getAttribute("aria-checked")).toBe("true");
    expect(storage.textContent).toContain("On for this launch.");

    act(() => cache(labs).click());
    expect(flags.readPart12Record().overrides["mobile.conversationCache"]).toBe("off");
    expect(cache(storage).getAttribute("aria-checked")).toBe("false");

    act(() => cache(storage).click());
    expect(flags.readPart12Record().overrides["mobile.conversationCache"]).toBeUndefined();
    expect(cache(labs).getAttribute("aria-checked")).toBe("true");

    // A kill locks both switches, which keep showing the stored choice.
    act(() => cache(labs).click());
    flags.killPart12Flags();
    act(() => switchFor("Native thread feed", labs)!.click());
    expect(cache(labs).disabled).toBe(true);
    expect(cache(storage).disabled).toBe(true);
    expect(cache(storage).getAttribute("aria-checked")).toBe("false");
  });

  it("reads entirely in Korean", async () => {
    env.locale = "ko";
    const { flags, SettingsLabsRouteScreen } = await setup({ source: "crash-loop" });
    flags.setPart12FlagOverride("mobile.feedThread", "native");
    await render(<SettingsLabsRouteScreen />);
    expect(container.querySelector("h1")?.textContent).toBe("실험실");
    expect(container.textContent).not.toContain("[missing:");
    act(() => button("다시 켜기")!.click());
    act(() => switchFor("네이티브 GOAT Bot 피드")!.click());
    expect(container.textContent).not.toContain("[missing:");
    expect(container.textContent).toContain("다음 실행부터 적용돼요.");
  });
});
