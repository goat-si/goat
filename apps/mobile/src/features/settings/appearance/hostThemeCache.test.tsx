// @vitest-environment jsdom
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { RegistryContext } from "@effect/atom-react";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { EnvironmentId } from "@goat2/contracts";

import {
  resolveHostThemeVariables,
  type MobileHostAppearance,
  type MobileThemeReview,
} from "../../../lib/hostAppearance";
import type { MobileThemeVariables } from "../../../lib/mobileTheme";
import { resetHotShellStoreForTests } from "../../../persistence/hot-shell-store";
import type { Preferences } from "../../../persistence/mobile-preferences";

const {
  focusedMachineAtom,
  getTransportSessionAtom,
  mockPreferencesAtom,
  mockUpdatePreferencesAtom,
  savedPatches,
  transportSessionAtoms,
} = await vi.hoisted(async () => {
  const Reactivity = await import("effect/reactivity");
  const Opt = await import("effect/Option");
  const focused = Reactivity.Atom.make<EnvironmentId | null>(null);
  const sessions = new Map<string, Atom.Writable<Option.Option<{ readonly client: unknown }>>>();
  const getSession = (envId: string) => {
    let atom = sessions.get(envId);
    if (!atom) {
      atom = Reactivity.Atom.make<Option.Option<{ readonly client: unknown }>>(Opt.none()).pipe(
        Reactivity.Atom.keepAlive,
      );
      sessions.set(envId, atom);
    }
    return atom;
  };
  const prefs = Reactivity.Atom.make<AsyncResult.AsyncResult<Preferences, never>>(
    Reactivity.AsyncResult.initial<Preferences, never>(),
  );
  const patches: Array<Partial<Preferences>> = [];
  const updatePrefs = Reactivity.Atom.writable(
    () => undefined,
    (ctx, patch: Partial<Preferences>) => {
      patches.push(patch);
      const current = ctx.get(prefs);
      const prev = Reactivity.AsyncResult.isSuccess(current) ? current.value : {};
      ctx.set(prefs, Reactivity.AsyncResult.success({ ...prev, ...patch }));
    },
  );
  return {
    focusedMachineAtom: focused,
    transportSessionAtoms: sessions,
    getTransportSessionAtom: getSession,
    mockPreferencesAtom: prefs,
    mockUpdatePreferencesAtom: updatePrefs,
    savedPatches: patches,
  };
});

vi.mock("react-native", () => ({
  AppState: { addEventListener: () => ({ remove: () => {} }) },
  Appearance: { getColorScheme: () => "light", setColorScheme: () => {} },
  Platform: { OS: "ios", select: (o: { ios?: unknown; default?: unknown }) => o.ios ?? o.default },
  Pressable: (props: {
    readonly children?: ReactNode;
    readonly onPress?: () => void;
    readonly testID?: string;
    readonly disabled?: boolean;
  }) => (
    <button data-testid={props.testID} disabled={props.disabled} onClick={props.onPress}>
      {props.children}
    </button>
  ),
  View: (props: { readonly children?: ReactNode; readonly testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  useColorScheme: () => "light",
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
}));
vi.mock("react-native-svg", () => ({
  default: ({ children }: { children?: ReactNode }) => <svg>{children}</svg>,
  Circle: () => null,
  Defs: () => null,
  RadialGradient: () => null,
  Stop: () => null,
}));
vi.mock("uniwind", () => ({
  ScopedTheme: ({ children }: { children?: ReactNode }) => <>{children}</>,
  ScopedVariables: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Uniwind: { updateCSSVariables: () => {} },
}));
vi.mock("../../../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));
vi.mock("../../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../components/SettingsSection", () => ({
  SettingsSection: ({ title, children }: { readonly title?: string; readonly children?: ReactNode }) => (
    <section data-section={title}>{children}</section>
  ),
}));
vi.mock("../components/SettingsSwitchRow", () => ({
  SettingsSwitchRow: (props: {
    readonly label: string;
    readonly subtitle?: string;
    readonly value: boolean;
    readonly disabled?: boolean;
    readonly onValueChange: (next: boolean) => void;
  }) => (
    <button
      data-label={props.label}
      data-value={String(props.value)}
      disabled={props.disabled}
      onClick={() => props.onValueChange(!props.value)}
    >
      {props.label}
      {props.subtitle ? `:${props.subtitle}` : ""}
    </button>
  ),
}));
vi.mock("../../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    source.replace(/\{(\w+)\}/g, (_m: string, k: string) => String(vars?.[k] ?? "")),
}));
vi.mock("../../../lib/materialYouPalette", () => ({
  isSystemColorsAvailable: false,
  readSystemColorPalettes: () => null,
}));
vi.mock("../../../state/preferences", () => ({
  mobilePreferencesAtom: mockPreferencesAtom,
  updateMobilePreferencesAtom: mockUpdatePreferencesAtom,
}));
vi.mock("../../../state/steadyShells", () => ({
  focusedMachineIdAtom: focusedMachineAtom,
}));
vi.mock("../../../state/session", () => ({
  environmentSession: {
    transportSessionValueAtom: (environmentId: string) => getTransportSessionAtom(environmentId),
  },
}));

import {
  AppearancePreferencesProvider,
  useAppearancePreferences,
} from "./AppearancePreferencesProvider";
import { HostAppearanceBridge } from "./HostAppearanceBridge";
import { ThemeAppearanceSection } from "./sections/ThemeAppearanceSection";
import { useHostAppearance } from "./useHostAppearance";

const ENV_A = "env-mac-a" as EnvironmentId;
const ENV_B = "env-mac-b" as EnvironmentId;

const REVIEW: MobileThemeReview = {
  generation: 7,
  snapshotId: "snap-7",
  expiresAt: "2026-12-12T12:00:15.000Z",
  applied: { themeId: "warm-paper" },
};

const WARM_PAPER_SETTINGS: MobileHostAppearance = {
  themeId: "warm-paper",
  environmentTheme: {
    id: "warm-paper",
    label: "Warm Paper",
    appearance: "light",
    colors: { canvas: "#f7f1e3", text: "#2b2620" },
  },
  layout: {
    composerStyle: "docked",
    cornerRadius: "sharp",
  },
  themeReview: REVIEW,
};

const EXPECTED_WARM_PAPER_VARS = resolveHostThemeVariables(WARM_PAPER_SETTINGS, "light");

function makeStreamingClient() {
  const listeners = new Set<(value: unknown) => void>();
  const pending: Array<unknown> = [];
  return {
    client: {
      "goat2.appearanceUpdates": () =>
        Stream.callback<unknown, never>((queue) =>
          Effect.acquireRelease(
            Effect.sync(() => {
              const push = (value: unknown) => {
                Queue.offerUnsafe(queue, value);
              };
              listeners.add(push);
              for (const queued of pending.splice(0)) push(queued);
              return push;
            }),
            (push) => Effect.sync(() => void listeners.delete(push)),
          ),
        ),
      "goat2.appearanceAction": () => Effect.succeed({ themeId: "default" }),
    },
    emit(value: unknown) {
      if (listeners.size === 0) {
        pending.push(value);
        return;
      }
      for (const push of listeners) push(value);
    },
  };
}

let registry: AtomRegistry.AtomRegistry;
let cleanup: (() => void) | null = null;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  resetHotShellStoreForTests();
  transportSessionAtoms.clear();
  savedPatches.length = 0;
  registry = AtomRegistry.make();
  registry.set(focusedMachineAtom, null);
  registry.set(mockPreferencesAtom, AsyncResult.initial());
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
});

async function flushMicrotasks() {
  for (let i = 0; i < 6; i += 1) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

describe("mobile host theme frame-0 cache, reconnect retention, and syncHostTheme toggle", () => {
  it("retains cached host colors across disconnect/reconnect, strips themeReview, and clears on explicit host clear", async () => {
    const snapshots: Array<MobileHostAppearance | null> = [];
    function Probe() {
      const host = useHostAppearance();
      snapshots.push(host.settings);
      return null;
    }

    const hostEl = document.createElement("div");
    const root = createRoot(hostEl);
    cleanup = () => {
      act(() => root.unmount());
      hostEl.remove();
    };

    const first = makeStreamingClient();
    registry.set(focusedMachineAtom, ENV_A);
    registry.set(getTransportSessionAtom(ENV_A), Option.some({ client: first.client }));

    await act(async () => {
      root.render(
        <RegistryContext.Provider value={registry}>
          <Probe />
        </RegistryContext.Provider>,
      );
    });

    first.emit(WARM_PAPER_SETTINGS);
    await flushMicrotasks();
    expect(snapshots.at(-1)?.environmentTheme?.id).toBe("warm-paper");
    expect(snapshots.at(-1)?.themeReview?.generation).toBe(7);

    // Disconnect (client -> null): colors must stay cached, transient review banner must clear.
    await act(async () => {
      registry.set(getTransportSessionAtom(ENV_A), Option.none());
    });
    await flushMicrotasks();
    expect(snapshots.at(-1)?.environmentTheme?.id).toBe("warm-paper");
    expect(snapshots.at(-1)?.themeReview).toBeUndefined();

    // Reconnect with a fresh client before it emits: colors stay cached without flashing to null.
    const second = makeStreamingClient();
    await act(async () => {
      registry.set(getTransportSessionAtom(ENV_A), Option.some({ client: second.client }));
    });
    await flushMicrotasks();
    expect(snapshots.at(-1)?.environmentTheme?.id).toBe("warm-paper");
    expect(snapshots.at(-1)?.themeReview).toBeUndefined();

    // Switching to another machine without a cached theme yields null (no theme bleed).
    await act(async () => {
      registry.set(focusedMachineAtom, ENV_B);
    });
    await flushMicrotasks();
    expect(snapshots.at(-1)).toBeNull();

    // Switch back to ENV_A and emit an explicit host clear -> cache clears.
    await act(async () => {
      registry.set(focusedMachineAtom, ENV_A);
    });
    await flushMicrotasks();
    second.emit({ themeId: "default" });
    await flushMicrotasks();
    expect(snapshots.at(-1)?.environmentTheme).toBeUndefined();

    await act(async () => {
      registry.set(getTransportSessionAtom(ENV_A), Option.none());
    });
    await flushMicrotasks();
    expect(snapshots.at(-1)).toBeNull();
  });

  it("hydrates the cached host theme synchronously on cold-launch Frame 0 with zero flash and no stale review banner", async () => {
    // Session 1: receive host theme + transient review banner, then unmount (simulating app quit).
    const first = makeStreamingClient();
    registry.set(focusedMachineAtom, ENV_A);
    registry.set(getTransportSessionAtom(ENV_A), Option.some({ client: first.client }));
    registry.set(mockPreferencesAtom, AsyncResult.success({}));

    const el1 = document.createElement("div");
    const root1 = createRoot(el1);
    await act(async () => {
      root1.render(
        <RegistryContext.Provider value={registry}>
          <AppearancePreferencesProvider>
            <HostAppearanceBridge />
          </AppearancePreferencesProvider>
        </RegistryContext.Provider>,
      );
    });
    first.emit(WARM_PAPER_SETTINGS);
    await flushMicrotasks();
    await act(async () => root1.unmount());
    el1.remove();

    // Session 2 (cold launch): HostAppearanceBridge NOT mounted yet, preferences still pending!
    const coldRegistry = AtomRegistry.make();
    coldRegistry.set(focusedMachineAtom, null);
    coldRegistry.set(mockPreferencesAtom, AsyncResult.initial());

    const frameZeroSnapshots: Array<{
      readonly vars: MobileThemeVariables;
      readonly review: MobileThemeReview | undefined;
    }> = [];
    function FrameZeroProbe() {
      const ctx = useAppearancePreferences();
      frameZeroSnapshots.push({
        vars: ctx.themeVariables,
        review: ctx.hostAppearance?.themeReview,
      });
      return null;
    }

    const el2 = document.createElement("div");
    const root2 = createRoot(el2);
    cleanup = () => {
      act(() => root2.unmount());
      el2.remove();
    };
    await act(async () => {
      root2.render(
        <RegistryContext.Provider value={coldRegistry}>
          <AppearancePreferencesProvider>
            <FrameZeroProbe />
          </AppearancePreferencesProvider>
        </RegistryContext.Provider>,
      );
    });

    // Frame 0 (first render!) must already have Warm Paper variables and NO stale themeReview!
    expect(frameZeroSnapshots[0]?.vars).toEqual(EXPECTED_WARM_PAPER_VARS);
    expect(frameZeroSnapshots[0]?.review).toBeUndefined();
  });

  it("lets the user opt out via syncHostTheme in Settings -> Appearance and preserves opt-out on Frame 0", async () => {
    const stream = makeStreamingClient();
    registry.set(focusedMachineAtom, ENV_A);
    registry.set(getTransportSessionAtom(ENV_A), Option.some({ client: stream.client }));
    registry.set(mockPreferencesAtom, AsyncResult.success({}));

    let latestVars: MobileThemeVariables | null = null;
    let latestDocked = false;
    function Inspector() {
      const ctx = useAppearancePreferences();
      latestVars = ctx.themeVariables;
      latestDocked = ctx.layoutTokens.docked;
      return null;
    }

    const el = document.createElement("div");
    document.body.append(el);
    const root = createRoot(el);
    cleanup = () => {
      act(() => root.unmount());
      el.remove();
    };

    await act(async () => {
      root.render(
        <RegistryContext.Provider value={registry}>
          <AppearancePreferencesProvider>
            <HostAppearanceBridge />
            <ThemeAppearanceSection />
            <Inspector />
          </AppearancePreferencesProvider>
        </RegistryContext.Provider>,
      );
    });

    stream.emit(WARM_PAPER_SETTINGS);
    await flushMicrotasks();

    // Default ON: host colors, layout, and live review banner are active.
    expect(latestVars).toEqual(EXPECTED_WARM_PAPER_VARS);
    expect(latestDocked).toBe(true);
    expect(el.querySelector('[data-testid="host-appearance-review"]')).not.toBeNull();

    const toggle = el.querySelector<HTMLButtonElement>('button[data-label="Sync computer theme"]');
    expect(toggle).not.toBeNull();
    expect(toggle?.dataset.value).toBe("true");

    // Toggle OFF: reverts colors & layout to phone defaults, suppresses review banner, persists pref.
    await act(async () => {
      toggle?.click();
    });
    await flushMicrotasks();

    expect(toggle?.dataset.value).toBe("false");
    expect(latestVars).not.toEqual(EXPECTED_WARM_PAPER_VARS);
    expect(latestDocked).toBe(false);
    expect(el.querySelector('[data-testid="host-appearance-review"]')).toBeNull();
    expect(savedPatches).toContainEqual({ syncHostTheme: false });

    // Toggling back ON immediately re-applies the host theme and layout, then turn OFF again for cold-launch check.
    await act(async () => {
      toggle?.click();
    });
    await flushMicrotasks();
    expect(toggle?.dataset.value).toBe("true");
    expect(latestVars).toEqual(EXPECTED_WARM_PAPER_VARS);
    expect(latestDocked).toBe(true);

    await act(async () => {
      toggle?.click();
    });
    await flushMicrotasks();
    expect(toggle?.dataset.value).toBe("false");
    expect(latestVars).not.toEqual(EXPECTED_WARM_PAPER_VARS);

    // Simulate cold launch with syncHostTheme=false persisted and preferences atom still pending:
    // Frame 0 must NOT flash the cached host colors!
    await act(async () => root.unmount());
    el.remove();
    cleanup = null;

    const coldRegistry = AtomRegistry.make();
    coldRegistry.set(focusedMachineAtom, null);
    coldRegistry.set(mockPreferencesAtom, AsyncResult.initial());
    let coldFrameZeroVars: MobileThemeVariables | null = null;
    function ColdProbe() {
      const ctx = useAppearancePreferences();
      if (coldFrameZeroVars === null) coldFrameZeroVars = ctx.themeVariables;
      return null;
    }

    const el2 = document.createElement("div");
    const root2 = createRoot(el2);
    cleanup = () => {
      act(() => root2.unmount());
      el2.remove();
    };
    await act(async () => {
      root2.render(
        <RegistryContext.Provider value={coldRegistry}>
          <AppearancePreferencesProvider>
            <ColdProbe />
          </AppearancePreferencesProvider>
        </RegistryContext.Provider>,
      );
    });
    expect(coldFrameZeroVars).not.toEqual(EXPECTED_WARM_PAPER_VARS);
  });
});
