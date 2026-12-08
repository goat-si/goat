// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { AsyncResult } from "effect/reactivity";

const mocks = vi.hoisted(() => ({
  languagePreference: "en" as string,
  gtStoreLocale: "en" as string,
  pendingNativeWrites: [] as Array<() => void>,
  nativeLocales: ["en_US", "en-US"] as string[],
}));

vi.mock("./intl-polyfills", () => ({}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  TurboModuleRegistry: {
    get: (name: string) =>
      name === "GtReactNative"
        ? {
            getNativeLocales: () => mocks.nativeLocales,
          }
        : null,
  },
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => AsyncResult.success({ language: mocks.languagePreference }),
}));

vi.mock("../state/preferences", () => ({
  mobilePreferencesAtom: {},
}));

vi.mock("gt-react-native", () => ({
  initializeGT: vi.fn(),
  GTProvider: (props: { locale?: string; children?: ReactNode }) => {
    // Simulates iOS RN New Architecture TurboModule behavior where `nativeStoreSet` is async
    // (void) while `nativeStoreGet` is synchronous: the first render with a new `props.locale`
    // queues the native write, so `useLocale()` still reads the previous locale until a
    // subsequent render after the native queue flushes.
    if (props.locale && props.locale !== mocks.gtStoreLocale) {
      const next = props.locale;
      mocks.pendingNativeWrites.push(() => {
        mocks.gtStoreLocale = next;
      });
    }
    return <div data-testid="gt-provider">{props.children}</div>;
  },
  useLocale: () => mocks.gtStoreLocale,
  useGT: () => (source: string) => `[${mocks.gtStoreLocale}] ${source}`,
}));

const { I18nProvider } = await import("./I18nProvider");
const { useSafeGT } = await import("./safeGT");

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function Probe() {
  const gt = useSafeGT();
  return <span data-testid="probe">{gt("Settings")}</span>;
}

describe("I18nProvider", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mocks.languagePreference = "en";
    mocks.gtStoreLocale = "en";
    mocks.pendingNativeWrites = [];
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("re-syncs GTProvider after an async nativeStoreSet lag so locale switches take effect without restarting", () => {
    const host = document.createElement("div");
    const root = createRoot(host);

    act(() => {
      root.render(
        <I18nProvider>
          <Probe />
        </I18nProvider>,
      );
    });
    expect(host.querySelector('[data-testid="probe"]')?.textContent).toBe("[en] Settings");

    // Switch preference from en -> ko. On the first render, GTProvider's async nativeStoreSet
    // has not flushed yet, so useLocale() still reports "en".
    mocks.languagePreference = "ko";
    act(() => {
      root.render(
        <I18nProvider>
          <Probe />
        </I18nProvider>,
      );
    });
    expect(mocks.pendingNativeWrites.length).toBeGreaterThan(0);

    // Flush the queued native write and advance the sync timer.
    act(() => {
      for (const flush of mocks.pendingNativeWrites.splice(0)) flush();
      vi.advanceTimersByTime(32);
    });

    expect(host.querySelector('[data-testid="probe"]')?.textContent).toBe("[ko] Settings");

    act(() => {
      root.unmount();
    });
  });

  it("stops retrying after a bounded number of attempts if the native locale never changes", () => {
    const host = document.createElement("div");
    const root = createRoot(host);

    mocks.languagePreference = "ko";
    act(() => {
      root.render(
        <I18nProvider>
          <Probe />
        </I18nProvider>,
      );
    });

    // Do NOT flush pendingNativeWrites; stepping past the retry cap must settle with zero pending timers.
    for (let step = 0; step < 25; step += 1) {
      act(() => {
        vi.advanceTimersByTime(300);
      });
    }
    expect(vi.getTimerCount()).toBe(0);

    // Switching back to English and then returning to Korean resets the retry budget.
    mocks.languagePreference = "en";
    act(() => {
      root.render(
        <I18nProvider>
          <Probe />
        </I18nProvider>,
      );
    });
    mocks.languagePreference = "ko";
    act(() => {
      root.render(
        <I18nProvider>
          <Probe />
        </I18nProvider>,
      );
    });
    act(() => {
      for (const flush of mocks.pendingNativeWrites.splice(0)) flush();
      vi.advanceTimersByTime(32);
    });
    expect(host.querySelector('[data-testid="probe"]')?.textContent).toBe("[ko] Settings");

    act(() => {
      root.unmount();
    });
  });
});
