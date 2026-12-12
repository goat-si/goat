// @vitest-environment jsdom
import { PROTECTED_SECRET_ARM_DELAY_MS, PROTECTED_SECRET_AUTO_HIDE_MS } from "@goat2/client";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { Platform } from "react-native";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const harness = vi.hoisted(() => ({
  appState: [] as Array<(next: string) => void>,
  blur: [] as Array<() => void>,
  focus: [] as Array<() => void>,
  copied: [] as string[],
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: (props: {
    children?: ReactNode;
    accessibilityLabel?: string;
    accessibilityElementsHidden?: boolean;
    importantForAccessibility?: string;
  }) => (
    <div
      aria-label={props.accessibilityLabel}
      aria-hidden={props.accessibilityElementsHidden ? "true" : undefined}
      data-ax-important={props.importantForAccessibility}
    >
      {props.children}
    </div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    accessibilityLabel?: string;
    accessibilityState?: { disabled?: boolean; busy?: boolean };
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      aria-label={props.accessibilityLabel}
      aria-busy={props.accessibilityState?.busy ? "true" : undefined}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
  AppState: {
    currentState: "active",
    addEventListener: (event: string, listener: (next: string) => void) => {
      const list =
        event === "blur" ? harness.blur : event === "focus" ? harness.focus : harness.appState;
      list.push(listener as never);
      return { remove: () => list.splice(list.indexOf(listener as never), 1) };
    },
  },
}));

vi.mock("expo-clipboard", () => ({
  setStringAsync: vi.fn(async (value: string) => {
    harness.copied.push(value);
  }),
}));

vi.mock("expo-haptics", () => ({
  selectionAsync: vi.fn(async () => {}),
}));

vi.mock("./AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("./AppText", () => ({
  AppText: (props: {
    children?: ReactNode;
    accessibilityElementsHidden?: boolean;
    importantForAccessibility?: string;
  }) => (
    <span
      aria-hidden={props.accessibilityElementsHidden ? "true" : undefined}
      data-ax-important={props.importantForAccessibility}
    >
      {props.children}
    </span>
  ),
  AppTextInput: (props: {
    accessibilityLabel: string;
    accessibilityValue?: { text?: string };
    contextMenuHidden?: boolean;
    value: string;
    secureTextEntry?: boolean;
    editable?: boolean;
    onChangeText: (value: string) => void;
  }) => (
    <input
      aria-label={props.accessibilityLabel}
      data-ax-value={props.accessibilityValue?.text}
      data-context-menu-hidden={props.contextMenuHidden ? "true" : "false"}
      value={props.value}
      type={props.secureTextEntry ? "password" : "text"}
      disabled={!props.editable}
      onInput={(event) => props.onChangeText(event.currentTarget.value)}
    />
  ),
}));

import { PlainSecretTextInput } from "./PlainSecretTextInput";
import { ProtectedSecretValue } from "./ProtectedSecretValue";
import { initAndroidWindowFocusTracking } from "./useSecretReveal";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  harness.appState.length = 0;
  harness.copied.length = 0;
  vi.useRealTimers();
  vi.clearAllMocks();
});

describe("Mobile 4-layer protected secret controls", () => {
  for (const outcome of ["resolve", "reject"] as const) {
    it(`keeps the secret masked until protection ${outcome}s`, async () => {
      vi.useFakeTimers();
      (Platform as { OS: string }).OS = "android";
      let resolve!: () => void;
      let reject!: (error: Error) => void;
      const pending = new Promise<void>((yes, no) => { resolve = yes; reject = no; });
      const setSecureWindow = vi.fn((active: boolean) => active ? pending : Promise.resolve());
      const warning = vi.spyOn(console, "warn").mockImplementation(() => {});
      vi.stubGlobal("expo", { modules: { GoatNativeControls: { setSecureWindow } } });
      const container = document.createElement("div");
      const root = createRoot(container);
      try {
        await act(async () => root.render(<ProtectedSecretValue value="example-secret" />));
        await act(async () => vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS));
        await act(async () => container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]')!.click());
        expect(container.textContent).not.toContain("example-secret");
        await act(async () => { if (outcome === "resolve") resolve(); else reject(new Error("failure")); });
        if (outcome === "resolve") expect(container.textContent).toContain("example-secret");
        else { expect(container.textContent).not.toContain("example-secret"); expect(warning).toHaveBeenCalled(); }
      } finally {
        await act(async () => root.unmount());
        (Platform as { OS: string }).OS = "ios";
        vi.unstubAllGlobals();
        warning.mockRestore();
      }
    });
  }
  it("holds the secure window while a value is revealed and releases it on unmount", async () => {
    vi.useFakeTimers();
    (Platform as { OS: string }).OS = "android";
    const setSecureWindow = vi.fn();
    vi.stubGlobal("expo", { modules: { GoatNativeControls: { setSecureWindow } } });
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => root.render(<ProtectedSecretValue value="example" />));
      await act(async () => vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS));
      await act(async () => container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]')!.click());
      expect(setSecureWindow).toHaveBeenCalledWith(true);
      await act(async () => root.unmount());
      expect(setSecureWindow).toHaveBeenLastCalledWith(false);
    } finally {
      (Platform as { OS: string }).OS = "ios";
      vi.unstubAllGlobals();
      (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    }
  });
  it("starts unarmed on cold boot when native GoatSecretInput.hasWindowFocus() reports false before any JS blur event arrives", async () => {
    vi.useFakeTimers();
    vi.stubGlobal("expo", {
      modules: { GoatSecretInput: { hasWindowFocus: () => false } },
    });
    initAndroidWindowFocusTracking();

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => {
        root.render(
          <PlainSecretTextInput
            accessibilityLabel="Cold unfocused secret"
            placeholder="Paste secret"
            value="sk-cold-native-unfocused"
            editable
            maskOnWindowBlur
            onChangeText={() => {}}
            onSubmitEditing={() => {}}
          />,
        );
        vi.advanceTimersByTime(5_000);
      });
      const toggle = () =>
        container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]')!;
      // Native snapshot reported unfocused at boot (zero blur events emitted): MUST remain unarmed!
      expect(toggle().disabled).toBe(true);

      // If native hasWindowFocus() throws, treat as fail-closed (unarmed).
      vi.stubGlobal("expo", {
        modules: {
          GoatSecretInput: {
            hasWindowFocus: () => {
              throw new Error("activity unavailable");
            },
          },
        },
      });
      await act(async () => {
        harness.appState.forEach((listener) => listener("active"));
        vi.advanceTimersByTime(5_000);
      });
      expect(toggle().disabled).toBe(true);

      // Once native activity attaches and reports true (even without a synthetic focus event), AppState active refreshes and starts a fresh 500ms settle.
      vi.stubGlobal("expo", {
        modules: { GoatSecretInput: { hasWindowFocus: () => true } },
      });
      await act(async () => {
        harness.appState.forEach((listener) => listener("active"));
      });
      await act(async () => {
        vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS - 1);
      });
      expect(toggle().disabled).toBe(true);
      await act(async () => {
        vi.advanceTimersByTime(1);
      });
      expect(toggle().disabled).toBe(false);
    } finally {
      await act(async () => root.unmount());
      vi.unstubAllGlobals();
      (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
      harness.focus.forEach((listener) => listener());
    }
  });

  it("keeps the very first mounted protected input unarmed when Android window blurred after boot before any secret mounted", async () => {
    vi.useFakeTimers();
    initAndroidWindowFocusTracking();
    // Simulate Android notification shade / window blur arriving before any secret surface ever mounts.
    harness.blur.forEach((listener) => listener());

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => {
        root.render(
          <PlainSecretTextInput
            accessibilityLabel="Cold secret"
            placeholder="Paste secret"
            value="sk-cold-mount-blur"
            editable
            maskOnWindowBlur
            onChangeText={() => {}}
            onSubmitEditing={() => {}}
          />,
        );
        vi.advanceTimersByTime(5_000);
      });
      const toggle = () =>
        container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]')!;
      expect(toggle().disabled).toBe(true);

      // Focus returns -> fresh 500ms settle -> unarmed at 499ms, armed at 500ms.
      await act(async () => {
        harness.focus.forEach((listener) => listener());
      });
      await act(async () => {
        vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS - 1);
      });
      expect(toggle().disabled).toBe(true);
      await act(async () => {
        vi.advanceTimersByTime(1);
      });
      expect(toggle().disabled).toBe(false);
    } finally {
      await act(async () => root.unmount());
      // Restore focused state for subsequent tests sharing the mocked AppState singleton.
      harness.focus.forEach((listener) => listener());
    }
  });

  it("enforces 500ms arming delay, 60s auto-hide, blur/background re-mask, and AX value masking on PlainSecretTextInput", async () => {
    vi.useFakeTimers();
    const container = document.createElement("div");
    const root = createRoot(container);
    const secretVal = "sk-mobile-secret-4411";

    try {
      await act(async () => {
        root.render(
          <PlainSecretTextInput
            accessibilityLabel={`Secret ${secretVal}`}
            placeholder="Paste secret"
            value={secretVal}
            editable
            maskOnWindowBlur
            onChangeText={() => {}}
            onSubmitEditing={() => {}}
          />,
        );
      });

      const input = () => container.querySelector<HTMLInputElement>("input")!;
      const toggle = () =>
        container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]')!;

      // Never leaks secret into accessibilityLabel; context menu hidden while masked.
      expect(input().getAttribute("aria-label")).not.toContain(secretVal);
      expect(input().getAttribute("data-ax-value")).toBe("Hidden");
      expect(input().getAttribute("data-context-menu-hidden")).toBe("true");
      expect(input().type).toBe("password");

      // Blocked during 500ms clickjacking-defense arming window.
      expect(toggle().disabled).toBe(true);
      await act(async () => {
        vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS - 1);
      });
      expect(toggle().disabled).toBe(true);

      // Arms at 500ms and permits reveal.
      await act(async () => {
        vi.advanceTimersByTime(1);
      });
      expect(toggle().disabled).toBe(false);
      await act(async () => {
        toggle().click();
      });
      expect(input().type).toBe("text");

      // Auto-hides at 60s.
      await act(async () => {
        vi.advanceTimersByTime(PROTECTED_SECRET_AUTO_HIDE_MS - 1);
      });
      expect(input().type).toBe("text");
      await act(async () => {
        vi.advanceTimersByTime(1);
      });
      expect(input().type).toBe("password");

      // Reveal again, then AppState background -> immediate mask & arming suspended while backgrounded.
      await act(async () => {
        toggle().click();
      });
      expect(input().type).toBe("text");
      await act(async () => {
        harness.appState.forEach((listener) => listener("background"));
      });
      expect(input().type).toBe("password");
      expect(toggle().disabled).toBe(true);

      // Long backgrounding (5s) must NOT arm the control before returning to active foreground.
      await act(async () => {
        vi.advanceTimersByTime(5_000);
      });
      expect(toggle().disabled).toBe(true);

      // Returning to active foreground starts a fresh 500ms settle (unarmed at 499ms, armed at 500ms).
      await act(async () => {
        harness.appState.forEach((listener) => listener("active"));
      });
      await act(async () => {
        vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS - 1);
      });
      expect(toggle().disabled).toBe(true);
      await act(async () => {
        vi.advanceTimersByTime(1);
      });
      expect(toggle().disabled).toBe(false);

      // Even while masked, Android window blur suspends arming until focus returns + 500ms.
      await act(async () => {
        harness.blur.forEach((listener) => listener());
      });
      expect(toggle().disabled).toBe(true);
      await act(async () => {
        vi.advanceTimersByTime(5_000);
      });
      expect(toggle().disabled).toBe(true);
      await act(async () => {
        harness.focus.forEach((listener) => listener());
      });
      await act(async () => {
        vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS - 1);
      });
      expect(toggle().disabled).toBe(true);
      await act(async () => {
        vi.advanceTimersByTime(1);
      });
      expect(toggle().disabled).toBe(false);

      // Mixed ordering: Android blur + AppState background -> AppState active while STILL blurred MUST stay unarmed until focus returns + 500ms.
      await act(async () => {
        harness.blur.forEach((listener) => listener());
        harness.appState.forEach((listener) => listener("background"));
      });
      expect(toggle().disabled).toBe(true);
      await act(async () => {
        harness.appState.forEach((listener) => listener("active"));
        vi.advanceTimersByTime(5_000);
      });
      expect(toggle().disabled).toBe(true);
      await act(async () => {
        harness.focus.forEach((listener) => listener());
      });
      await act(async () => {
        vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS - 1);
      });
      expect(toggle().disabled).toBe(true);
      await act(async () => {
        vi.advanceTimersByTime(1);
      });
      expect(toggle().disabled).toBe(false);

      // Disable -> Android window blur while disabled -> re-enable: MUST stay unarmed until focus returns + 500ms.
      await act(async () => {
        root.render(
          <PlainSecretTextInput
            accessibilityLabel="Secret"
            placeholder="Paste secret"
            value={secretVal}
            editable={false}
            maskOnWindowBlur
            onChangeText={() => {}}
            onSubmitEditing={() => {}}
          />,
        );
      });
      await act(async () => {
        harness.blur.forEach((listener) => listener());
      });
      await act(async () => {
        root.render(
          <PlainSecretTextInput
            accessibilityLabel="Secret"
            placeholder="Paste secret"
            value={secretVal}
            editable
            maskOnWindowBlur
            onChangeText={() => {}}
            onSubmitEditing={() => {}}
          />,
        );
        vi.advanceTimersByTime(5_000);
      });
      expect(toggle().disabled).toBe(true);

      // A newly mounted protected input while Android window is already blurred MUST also stay unarmed until focus returns.
      const secondContainer = document.createElement("div");
      const secondRoot = createRoot(secondContainer);
      try {
        await act(async () => {
          secondRoot.render(
            <PlainSecretTextInput
              accessibilityLabel="Second secret"
              placeholder="Paste secret"
              value={secretVal}
              editable
              maskOnWindowBlur
              onChangeText={() => {}}
              onSubmitEditing={() => {}}
            />,
          );
          vi.advanceTimersByTime(5_000);
        });
        const secondToggle = () =>
          secondContainer.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]')!;
        expect(secondToggle().disabled).toBe(true);

        // Once focus returns, both surfaces start a fresh 500ms settle.
        await act(async () => {
          harness.focus.forEach((listener) => listener());
        });
        await act(async () => {
          vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS - 1);
        });
        expect(toggle().disabled).toBe(true);
        expect(secondToggle().disabled).toBe(true);
        await act(async () => {
          vi.advanceTimersByTime(1);
        });
        expect(toggle().disabled).toBe(false);
        expect(secondToggle().disabled).toBe(false);
      } finally {
        await act(async () => secondRoot.unmount());
      }
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("hides raw secret from accessibility tree and gates reveal & copy by 500ms arming in ProtectedSecretValue", async () => {
    vi.useFakeTimers();
    const container = document.createElement("div");
    const root = createRoot(container);
    const code = "WXYZ-8842";

    try {
      await act(async () => {
        root.render(<ProtectedSecretValue value={code} label="Verification code" allowCopy />);
      });

      const showBtn = () =>
        container.querySelector<HTMLButtonElement>('button[aria-label="Show secret"]')!;
      const copyBtn = () =>
        container.querySelector<HTMLButtonElement>('button[aria-label="Copy sensitive value"]')!;

      // Masked initially; value never in textContent or aria-labels; both buttons unarmed.
      expect(container.textContent).not.toContain(code);
      expect(container.innerHTML).not.toContain(code);
      expect(showBtn().disabled).toBe(true);
      expect(copyBtn().disabled).toBe(true);

      await act(async () => {
        vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS);
      });
      expect(showBtn().disabled).toBe(false);
      expect(copyBtn().disabled).toBe(false);

      // Copy succeeds after arming (the clipboard module loads on first use, lazyNativeModules.ts).
      await act(async () => {
        copyBtn().click();
        await vi.dynamicImportSettled();
      });
      expect(harness.copied).toEqual([code]);

      // Reveal shows value inside an accessibility-hidden container, then auto-hides at 60s.
      await act(async () => {
        showBtn().click();
      });
      expect(container.textContent).toContain(code);
      const hiddenSpan = [...container.querySelectorAll("span")].find((el) =>
        el.textContent?.includes(code),
      );
      expect(hiddenSpan?.getAttribute("aria-hidden")).toBe("true");
      expect(hiddenSpan?.getAttribute("data-ax-important")).toBe("no-hide-descendants");

      await act(async () => {
        vi.advanceTimersByTime(PROTECTED_SECRET_AUTO_HIDE_MS);
      });
      expect(container.textContent).not.toContain(code);
    } finally {
      await act(async () => root.unmount());
    }
  });
});
