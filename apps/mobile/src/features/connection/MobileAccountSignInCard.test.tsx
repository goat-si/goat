// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const PKCE = {
  codeVerifier: "verifier-0123456789abcdefghijklmnopqrstuvwxyz0123",
  codeChallenge: "challenge",
  codeChallengeMethod: "S256" as const,
  state: "state-0123456789abcdefghij",
};
const CALLBACK_OK = `goat2://oauth/callback?state=${PKCE.state}&handoff=handoff-1`;
const CALLBACK_WRONG_STATE = "goat2://oauth/callback?state=state-zzzzzzzzzzzzzzzzzzzz&handoff=handoff-1";

const mocks = vi.hoisted(() => ({
  platform: { OS: "android" as "android" | "ios" },
  urlListeners: new Set<(event: { url: string }) => void>(),
  open: vi.fn(),
  redeem: vi.fn(),
  poll: vi.fn(),
  start: vi.fn(),
  signInWithApple: vi.fn(),
  applySignedInPayload: vi.fn(),
  storeListeners: new Set<() => void>(),
  snapshot: {
    status: "signed_out",
    account: null,
    roomState: "disconnected",
    pendingApproval: null,
    error: null,
  } as Record<string, unknown>,
}));

vi.mock("react-native", () => ({
  Platform: mocks.platform,
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
  ActivityIndicator: () => null,
  Linking: {
    addEventListener: (_event: string, listener: (event: { url: string }) => void) => {
      mocks.urlListeners.add(listener);
      return { remove: () => mocks.urlListeners.delete(listener) };
    },
  },
}));
vi.mock("expo-constants", () => ({ default: { expoConfig: { scheme: "goat2" } } }));
vi.mock("./MobileAppleSignInButton", async () => ({
  MobileAppleSignInButton: (props: { disabled: boolean; onPress: () => void }) =>
    mocks.platform.OS === "ios" ? <button disabled={props.disabled} onClick={props.onPress}>Sign in with Apple</button> : null,
}));
vi.mock("../cloud/mobileAppleSignIn", () => ({
  signInWithApple: (...args: unknown[]) => mocks.signInWithApple(...args),
}));
vi.mock("expo-haptics", () => ({
  notificationAsync: async () => {},
  NotificationFeedbackType: { Success: "success" },
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; testID?: string }) => (
    <span data-testid={props.testID}>{props.children}</span>
  ),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    source.replace(/\{(\w+)\}/g, (_, key: string) => String(vars?.[key] ?? "")),
}));
vi.mock("../../native/lazyNativeModules", () => ({
  loadDevice: async () => ({ deviceName: "Pixel 7" }),
  loadPenNative: async () => ({}),
}));
vi.mock("../cloud/mobileCloudSession", () => {
  const emit = (patch: Record<string, unknown>) => {
    mocks.snapshot = { ...mocks.snapshot, ...patch };
    for (const listener of [...mocks.storeListeners]) listener();
  };
  return {
    MOBILE_CLOUD_NOISE_KEY: "noise-key-ref",
    mobileCloudSession: {
      subscribe: (listener: () => void) => {
        mocks.storeListeners.add(listener);
        return () => mocks.storeListeners.delete(listener);
      },
      getSnapshot: () => mocks.snapshot,
      restore: async () => {},
      setSigningIn: () => emit({ status: "signing_in", error: null }),
      setError: (message: string) => emit({ status: "signed_out", error: message || null }),
      ensurePhoneIdentity: async () => ({ noiseKey: "noise-key" }),
      applySignedInPayload: (...args: unknown[]) => mocks.applySignedInPayload(...args),
      signOut: async () => {},
      requestDesktopApproval: async () => {},
      completeApprovedMachineConnection: async () => false,
    },
  };
});
vi.mock("../cloud/mobileOAuth", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../cloud/mobileOAuth")>()),
  createMobilePkceSession: async () => PKCE,
  startSignedMobileDeviceLogin: (...args: unknown[]) => mocks.start(...args),
  openSystemAuthBrowser: (...args: unknown[]) => mocks.open(...args),
  redeemMobileOAuthHandoff: (...args: unknown[]) => mocks.redeem(...args),
  pollSignedMobileDeviceTokenOnce: (...args: unknown[]) => mocks.poll(...args),
}));

import { MobileAccountSignInCard } from "./MobileAccountSignInCard";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
const nowMs = 1_765_320_000_000;

beforeEach(() => {
  vi.spyOn(Date, "now").mockReturnValue(nowMs);
  mocks.platform.OS = "android";
  mocks.urlListeners.clear();
  mocks.storeListeners.clear();
  mocks.snapshot = {
    status: "signed_out",
    account: null,
    roomState: "disconnected",
    pendingApproval: null,
    error: null,
  };
  mocks.open.mockReset();
  mocks.signInWithApple.mockReset();
  mocks.applySignedInPayload.mockReset().mockResolvedValue(undefined);
  mocks.redeem.mockReset().mockResolvedValue(undefined);
  mocks.poll.mockReset().mockReturnValue(new Promise(() => {}));
  mocks.start.mockReset().mockResolvedValue({
    provider: "google",
    deviceCode: "device-code-1",
    userCode: "ABCD-EFGH",
    verificationUri: "https://auth.trygoat.ai/device",
    expiresAtMs: nowMs + 600_000,
    intervalSec: 5,
  });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => root.render(<MobileAccountSignInCard />));
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

async function settle() {
  await act(async () => {
    for (let i = 0; i < 20; i++) await Promise.resolve();
  });
}

function button(label: string): HTMLButtonElement | null {
  return (
    [...container.querySelectorAll<HTMLButtonElement>("button")].find(
      (candidate) =>
        candidate.getAttribute("aria-label") === label || candidate.textContent === label,
    ) ?? null
  );
}

async function press(label: string) {
  const target = button(label);
  if (!target) throw new Error(`${label} button missing: ${container.textContent}`);
  await act(async () => target.click());
  await settle();
}

function deepLink(url: string) {
  act(() => {
    for (const listener of [...mocks.urlListeners]) listener({ url });
  });
}

const errorText = () => container.querySelector('[data-testid="mobile-account-error"]')?.textContent ?? null;

it("offers Apple alongside Google on iOS and uses the account bootstrap", async () => {
  expect(button("Sign in with Apple")).toBeNull();
  mocks.platform.OS = "ios";
  await act(async () => root.render(<MobileAccountSignInCard />));
  expect(button("Continue with Google")).not.toBeNull();
  mocks.signInWithApple.mockResolvedValueOnce({
    accountId: "test-account",
    email: "",
    provider: "apple",
    assertionJson: "{}",
    members: [],
  });
  await press("Sign in with Apple");
  expect(mocks.applySignedInPayload).toHaveBeenCalledWith({
    accountId: "test-account", email: "", provider: "apple", members: [],
  });
  expect(mocks.start).not.toHaveBeenCalled();
  expect(mocks.open).not.toHaveBeenCalled();
});

it("returns to both iOS providers when Apple authorization is cancelled", async () => {
  mocks.platform.OS = "ios";
  await act(async () => root.render(<MobileAccountSignInCard />));
  mocks.signInWithApple.mockRejectedValueOnce({ code: "ERR_REQUEST_CANCELED" });
  await press("Sign in with Apple");
  expect(button("Continue with Google")?.disabled).toBe(false);
  expect(button("Sign in with Apple")?.disabled).toBe(false);
  expect(errorText()).toBeNull();
  expect(mocks.applySignedInPayload).not.toHaveBeenCalled();
});

async function pausedAttempt() {
  mocks.open.mockResolvedValueOnce({ type: "dismiss" });
  await press("Continue with Google");
  expect(container.textContent).toContain("Sign-in isn't finished");
}

it("keeps the browser's internal user code off the sign-in waiting and resume cards", async () => {
  const browser = Promise.withResolvers<{ type: "dismiss" }>();
  mocks.open.mockReturnValueOnce(browser.promise);
  const { userCode } = await mocks.start.getMockImplementation()!();
  await press("Continue with Google");
  expect(container.textContent).toContain("Finish sign-in in your browser");
  expect(container.textContent?.includes(userCode)).toBe(false);
  await act(async () => browser.resolve({ type: "dismiss" }));
  expect(container.textContent).toContain("Sign-in isn't finished");
  expect(container.textContent?.includes(userCode)).toBe(false);
});

// #5608: with no enabled browser, Expo rejects openBrowserAsync and the card showed that native error verbatim.
describe("Google sign-in without a browser", () => {
  it("says how to get a browser instead of the native error, and never polls", async () => {
    mocks.open.mockRejectedValueOnce(
      Object.assign(
        new Error(
          "Call to function 'ExpoWebBrowser.openBrowserAsync' has been rejected.\n→ Caused by: No matching browser activity found",
        ),
        { code: "ERR_NO_MATCHING_ACTIVITY" },
      ),
    );
    await press("Continue with Google");
    expect(errorText()).toBe(
      "No browser can open sign-in. Turn on or install a browser such as Chrome, then try again.",
    );
    expect(container.textContent).not.toContain("ExpoWebBrowser");
    expect(mocks.redeem).not.toHaveBeenCalled();
    expect(mocks.poll).not.toHaveBeenCalled();
    // The same button retries once a browser is on.
    expect(button("Continue with Google")?.disabled).toBe(false);
  });
});

// #5593: Android's auth session answers "dismiss" whenever GOAT comes back to the front, so returning through the app
// icon threw the attempt away with "Sign-in was cancelled".
describe("Google sign-in interrupted on Android", () => {
  it("keeps the attempt and continues it in the same browser flow until a verified callback", async () => {
    await pausedAttempt();
    expect(errorText()).toBeNull();
    expect(mocks.poll).not.toHaveBeenCalled();
    const [firstUrl, firstRedirect] = mocks.open.mock.calls[0]!;

    mocks.open.mockResolvedValueOnce({ type: "success", url: CALLBACK_OK });
    await press("Continue signing in");
    expect(mocks.open).toHaveBeenCalledTimes(2);
    expect(mocks.open.mock.calls[1]!.slice(0, 2)).toEqual([firstUrl, firstRedirect]);
    expect(mocks.start).toHaveBeenCalledTimes(1);
    expect(mocks.redeem.mock.calls).toEqual([
      [{ deviceCode: "device-code-1", handoffCode: "handoff-1", codeVerifier: PKCE.codeVerifier }],
    ]);
    expect(mocks.poll).toHaveBeenCalledTimes(1);
    expect(mocks.redeem.mock.invocationCallOrder[0]!).toBeLessThan(
      mocks.poll.mock.invocationCallOrder[0]!,
    );
  });

  it("refuses a callback whose state does not match, without redeeming or polling", async () => {
    await pausedAttempt();
    mocks.open.mockResolvedValueOnce({ type: "success", url: CALLBACK_WRONG_STATE });
    await press("Continue signing in");
    expect(errorText()).toBe("OAuth state mismatch. Please try signing in again.");
    expect(mocks.redeem).not.toHaveBeenCalled();
    expect(mocks.poll).not.toHaveBeenCalled();
  });

  it("opens one browser for a double tap on Continue", async () => {
    await pausedAttempt();
    mocks.open.mockReturnValue(new Promise(() => {}));
    const target = button("Continue signing in")!;
    await act(async () => {
      target.click();
      target.click();
    });
    await settle();
    expect(mocks.open).toHaveBeenCalledTimes(2);
  });

  it("takes a callback that arrives as a link while paused once, and only once", async () => {
    await pausedAttempt();
    deepLink(CALLBACK_OK);
    await settle();
    deepLink(CALLBACK_OK);
    await settle();
    expect(mocks.redeem).toHaveBeenCalledTimes(1);
    expect(mocks.poll).toHaveBeenCalledTimes(1);
  });

  it("ignores a link that is not this app's sign-in callback", async () => {
    await pausedAttempt();
    deepLink(`goat2://pair?pen=x&state=${PKCE.state}&handoff=handoff-1`);
    await settle();
    expect(mocks.redeem).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Sign-in isn't finished");
  });

  it("keeps waiting when a callback link carries another attempt's state, and never redeems it", async () => {
    await pausedAttempt();
    deepLink(CALLBACK_WRONG_STATE);
    await settle();
    expect(mocks.redeem).not.toHaveBeenCalled();
    expect(errorText()).toBeNull();
    expect(container.textContent).toContain("Sign-in isn't finished");
    deepLink(CALLBACK_OK);
    await settle();
    expect(mocks.redeem).toHaveBeenCalledTimes(1);
    expect(mocks.poll).toHaveBeenCalledTimes(1);
  });

  it("drops a callback or browser answer after Cancel", async () => {
    await pausedAttempt();
    await press("Cancel");
    expect(container.textContent).not.toContain("Sign-in isn't finished");
    deepLink(CALLBACK_OK);
    await settle();
    expect(mocks.redeem).not.toHaveBeenCalled();

    await pausedAttempt();
    const browser = Promise.withResolvers<{ type: string; url?: string }>();
    mocks.open.mockReturnValueOnce(browser.promise);
    await press("Continue signing in");
    await press("Cancel");
    await act(async () => browser.resolve({ type: "success", url: CALLBACK_OK }));
    await settle();
    expect(mocks.redeem).not.toHaveBeenCalled();
    expect(mocks.poll).not.toHaveBeenCalled();
  });

  it("drops the paused attempt when a new one starts", async () => {
    await pausedAttempt();
    // "Try again" starts a fresh attempt with a new device code; the old callback no longer counts.
    mocks.open.mockReturnValueOnce(new Promise(() => {}));
    await press("Try again");
    expect(mocks.start).toHaveBeenCalledTimes(2);
    deepLink(CALLBACK_OK);
    await settle();
    expect(mocks.redeem).not.toHaveBeenCalled();
  });

  it("ends an expired attempt instead of continuing it", async () => {
    await pausedAttempt();
    vi.mocked(Date.now).mockReturnValue(nowMs + 600_001);
    await press("Continue signing in");
    expect(errorText()).toBe("Sign-in timed out. Try again.");
    expect(mocks.open).toHaveBeenCalledTimes(1);
    expect(mocks.redeem).not.toHaveBeenCalled();
    deepLink(CALLBACK_OK);
    await settle();
    expect(mocks.redeem).not.toHaveBeenCalled();
  });

  it("ends a paused attempt on its own when it expires", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      await pausedAttempt();
      vi.mocked(Date.now).mockReturnValue(nowMs + 600_001);
      await act(async () => vi.advanceTimersByTime(600_001));
      await settle();
      expect(errorText()).toBe("Sign-in timed out. Try again.");
      expect(container.textContent).not.toContain("Sign-in isn't finished");
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not redeem a callback that arrives after the card is gone", async () => {
    const browser = Promise.withResolvers<{ type: string; url?: string }>();
    mocks.open.mockReturnValueOnce(browser.promise);
    await press("Continue with Google");
    act(() => root.unmount());
    await act(async () => browser.resolve({ type: "success", url: CALLBACK_OK }));
    await settle();
    expect(mocks.redeem).not.toHaveBeenCalled();
    root = createRoot(container);
  });

  it("does not poll when the handoff is refused", async () => {
    mocks.redeem.mockRejectedValueOnce(new Error("Sign-in handoff was rejected by the auth service."));
    mocks.open.mockResolvedValueOnce({ type: "success", url: CALLBACK_OK });
    await press("Continue with Google");
    expect(errorText()).toBe("Sign-in handoff was rejected by the auth service.");
    expect(mocks.poll).not.toHaveBeenCalled();
  });
});

describe("Google sign-in cancelled on iOS", () => {
  it("keeps today's cancel message and offers no continue", async () => {
    mocks.platform.OS = "ios";
    mocks.open.mockResolvedValueOnce({ type: "cancel" });
    await press("Continue with Google");
    expect(errorText()).toBe("Sign-in was cancelled before verification completed.");
    expect(button("Continue signing in")).toBeNull();

    mocks.open.mockResolvedValueOnce({ type: "dismiss" });
    await press("Continue with Google");
    expect(errorText()).toBe("Sign-in was cancelled before verification completed.");
    expect(mocks.redeem).not.toHaveBeenCalled();
  });
});
