// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FleetMachine, FleetSnapshot, PhoneRow } from "@goat2/contracts-rs";
import { __resetCloudAccountStoreForTests, buildFakeAccountSnapshot } from "../auth/cloudAccountClient.ts";
import { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { OutboxEntry } from "../host/outbox.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { ClientFrame, HostFrame } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  ACCOUNT_LOCAL_ONLY_STORAGE_KEY,
  AccountSettingsMain,
  AccountSettingsPage,
  SETTINGS_ACCOUNT_PATH,
  getAccountInitials,
  openSafeExternalUrl,
  readLocalOnlyPreference,
  sanitizeAvatarUrl,
  sanitizeExternalUrl,
  writeLocalOnlyPreference,
  type AccountProfile,
  type AccountSettingsPageProps,
} from "./AccountSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class ScriptedTransport implements Transport {
  state: ConnectionState = "connecting";
  sent: ClientFrame[] = [];
  private frames = new Set<(f: HostFrame) => void>();
  private states = new Set<(s: ConnectionState) => void>();
  send(f: ClientFrame) {
    this.sent.push(f);
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frames.add(cb);
    return () => this.frames.delete(cb);
  }
  onState(cb: (s: ConnectionState) => void) {
    this.states.add(cb);
    return () => this.states.delete(cb);
  }
  close() {
    this.setState("closed");
  }
  open() {
    this.setState("open");
  }
  setState(next: ConnectionState) {
    this.state = next;
    for (const cb of this.states) cb(next);
  }
  emit(f: HostFrame) {
    for (const cb of this.frames) cb(f);
  }
}

const memoryOutbox = () => {
  let entries: OutboxEntry[] = [];
  return {
    load: () => entries,
    save: (next: OutboxEntry[]) => {
      entries = next;
    },
  };
};

const cleanups: Array<() => void> = [];

beforeEach(() => {
  localStorage.clear();
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  localStorage.clear();
  document.body.innerHTML = "";
  document.documentElement.lang = "en";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function mountAccount(props: AccountSettingsPageProps = {}): {
  readonly container: HTMLDivElement;
  readonly rerender: (next: AccountSettingsPageProps) => void;
} {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(<AccountSettingsMain {...props} />);
  });
  return {
    container,
    rerender: (next) => {
      act(() => {
        root.render(<AccountSettingsMain {...next} />);
      });
    },
  };
}

function makeMachine(
  nodeId: string,
  name: string,
  state: FleetMachine["status"]["state"] = "online",
  overrides: {
    readonly path?: FleetMachine["status"]["path"];
    readonly lastSeenAt?: string | null;
    readonly version?: string | null;
  } = {},
): FleetMachine {
  return {
    status: {
      machine: { nodeId, name },
      state,
      path: overrides.path ?? null,
      directRoute: null,
      lastSeenAt: overrides.lastSeenAt === undefined ? null : overrides.lastSeenAt,
      version: overrides.version === undefined ? "2.1.0" : overrides.version,
    },
    sample: null,
  };
}

function makeProfile(overrides: Partial<AccountProfile> = {}): AccountProfile {
  return {
    accountId: "acct_01J9EXAMPLE",
    displayName: "Ada Lovelace",
    email: "ada@example.com",
    avatarUrl: "https://example.com/avatar.png",
    plan: {
      name: "Pro",
      entitlements: ["Remote sync", "Mobile pairing"],
    },
    ...overrides,
  };
}

async function flush(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await new Promise((resolve) => setTimeout(resolve, 25));
  });
}

describe("AccountSettingsPage helpers", () => {
  it("exports canonical path and alias", () => {
    expect(SETTINGS_ACCOUNT_PATH).toBe("/settings/account");
    expect(AccountSettingsPage).toBe(AccountSettingsMain);
  });

  it("computes initials cleanly from display name or email", () => {
    expect(getAccountInitials("Ada Lovelace")).toBe("AL");
    expect(getAccountInitials("Ada")).toBe("AD");
    expect(getAccountInitials("   ", "grace.hopper@example.com")).toBe("GH");
    expect(getAccountInitials("", "linus@example.com")).toBe("LI");
    expect(getAccountInitials("", null)).toBe("");
  });

  it("validates external and avatar URLs strictly (https, loopback http, raster base64 size cap)", () => {
    expect(sanitizeExternalUrl("https://example.com/auth")).toBe("https://example.com/auth");
    expect(sanitizeExternalUrl("http://localhost:3000/login")).toBe("http://localhost:3000/login");
    expect(sanitizeExternalUrl("http://127.0.0.1:4193/login")).toBe("http://127.0.0.1:4193/login");
    expect(sanitizeExternalUrl("http://example.com/auth")).toBeNull();
    expect(sanitizeExternalUrl("javascript:alert(1)")).toBeNull();
    expect(sanitizeExternalUrl("data:text/html,<script>1</script>")).toBeNull();
    expect(sanitizeAvatarUrl("data:image/png;base64,AAAA")).toBe("data:image/png;base64,AAAA");
    expect(sanitizeAvatarUrl("data:image/svg+xml,<svg/>")).toBeNull();
    expect(sanitizeAvatarUrl("http://example.com/avatar.png")).toBeNull();
    expect(sanitizeAvatarUrl(`data:image/png;base64,${"A".repeat(300_000)}`)).toBeNull();
    expect(sanitizeAvatarUrl("javascript:alert(1)")).toBeNull();

    const opened: string[] = [];
    expect(openSafeExternalUrl("javascript:alert(1)", (url) => opened.push(url))).toBe(false);
    expect(openSafeExternalUrl("http://example.com/verify", (url) => opened.push(url))).toBe(false);
    expect(openSafeExternalUrl("https://example.com/verify", (url) => opened.push(url))).toBe(true);
    expect(opened).toEqual(["https://example.com/verify"]);
  });

  it("reads and writes local-only preference in localStorage", () => {
    expect(readLocalOnlyPreference()).toBe(false);
    writeLocalOnlyPreference(true);
    expect(localStorage.getItem(ACCOUNT_LOCAL_ONLY_STORAGE_KEY)).toBe("true");
    expect(readLocalOnlyPreference()).toBe(true);
    writeLocalOnlyPreference(false);
    expect(localStorage.getItem(ACCOUNT_LOCAL_ONLY_STORAGE_KEY)).toBeNull();
    expect(readLocalOnlyPreference()).toBe(false);
  });
});

describe("AccountSettingsPage states and interactions", () => {
  it("renders signed-in profile, plan, entitlements, avatar error fallback, and sign-out flow", async () => {
    let resolveSignOut: (() => void) | undefined;
    const onSignOut = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          resolveSignOut = resolve;
        }),
    );

    const { container, rerender } = mountAccount({
      session: { status: "signed_in", profile: makeProfile() },
      linkedMachinesCount: 2,
      onlineMachinesCount: 1,
      linkedDevicesCount: 1,
      onSignOut,
    });

    expect(container.querySelector('[data-settings-page="account"]')).not.toBeNull();
    expect(container.textContent).toContain("Ada Lovelace");
    expect(container.textContent).toContain("ada@example.com");
    expect(container.querySelector("[data-account-id]")?.textContent).toBe("acct_••••MPLE");
    const toggleIdBtn = container.querySelector<HTMLButtonElement>("[data-account-id-toggle]");
    expect(toggleIdBtn).not.toBeNull();
    act(() => {
      toggleIdBtn?.click();
    });
    expect(container.querySelector("[data-account-id]")?.textContent).toBe("acct_01J9EXAMPLE");
    expect(container.textContent).toContain("Signed in");
    expect(container.textContent).toContain("Pro");
    expect(container.querySelector("[data-account-entitlements]")?.textContent).toContain("Remote sync");
    expect(container.querySelector("[data-account-entitlements]")?.textContent).toContain("Mobile pairing");
    expect(container.querySelector("[data-account-machines-count]")?.textContent).toContain("Linked machines · 2");
    expect(container.textContent).toContain("1 online right now");
    expect(container.querySelector("[data-account-phones-count]")?.textContent).toContain("Paired devices · 1");

    // Avatar image sets referrerPolicy="no-referrer" and falls back to initials circle on load error.
    const avatarImg = container.querySelector<HTMLImageElement>("[data-account-avatar-image]");
    expect(avatarImg).not.toBeNull();
    expect(avatarImg?.getAttribute("referrerpolicy")).toBe("no-referrer");
    act(() => {
      avatarImg?.dispatchEvent(new Event("error"));
    });
    expect(container.querySelector("[data-account-avatar-image]")).toBeNull();
    expect(container.querySelector("[data-account-avatar-fallback]")?.textContent).toBe("AL");

    // Sign out confirms via confirmDialog (fallback window.confirm) and keeps accessible name aligned with visible label.
    const confirmSpy = vi.spyOn(window, "confirm").mockReturnValueOnce(false).mockReturnValue(true);
    const signOutBtn = container.querySelector<HTMLButtonElement>("[data-account-sign-out]");
    expect(signOutBtn).not.toBeNull();
    expect(signOutBtn?.getAttribute("aria-label")).toBeNull();

    // Cancelled confirmation does not invoke onSignOut.
    act(() => {
      signOutBtn?.click();
    });
    await flush();
    expect(confirmSpy).toHaveBeenCalledTimes(1);
    expect(confirmSpy).toHaveBeenCalledWith("Sign out of Ada Lovelace on this device?");
    expect(onSignOut).toHaveBeenCalledTimes(0);

    // Confirmed sign-out disables while in-flight.
    act(() => {
      signOutBtn?.click();
    });
    await flush();
    expect(onSignOut).toHaveBeenCalledTimes(1);
    expect(signOutBtn?.disabled).toBe(true);
    expect(signOutBtn?.textContent).toContain("Signing out");

    await act(async () => {
      resolveSignOut?.();
      await Promise.resolve();
    });
    expect(signOutBtn?.disabled).toBe(false);

    // Rejecting sign-out displays an alert banner, which clears when session transitions.
    const failingSignOut = vi.fn().mockRejectedValue(new Error("Revoke failed"));
    rerender({
      session: { status: "signed_in", profile: makeProfile({ plan: null, avatarUrl: "javascript:alert(1)" }) },
      onSignOut: failingSignOut,
    });
    // Unsafe avatar URL is blocked immediately and falls back to initials.
    expect(container.querySelector("[data-account-avatar-image]")).toBeNull();
    expect(container.querySelector("[data-account-avatar-fallback]")?.textContent).toBe("AL");
    // Plan row is omitted when profile.plan is null.
    expect(container.querySelector("[data-account-entitlements]")).toBeNull();

    const signOutBtn2 = container.querySelector<HTMLButtonElement>("[data-account-sign-out]");
    act(() => {
      signOutBtn2?.click();
    });
    await flush();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Revoke failed");

    // Transitioning session status clears stale action error automatically.
    rerender({
      session: { status: "signed_out", localOnly: false },
    });
    expect(container.querySelector("[data-account-action-error]")).toBeNull();

    // Omits Sign Out button when onSignOut is not provided (zero dead buttons).
    rerender({
      session: { status: "signed_in", profile: makeProfile() },
    });
    expect(container.querySelector("[data-account-sign-out]")).toBeNull();
  });

  it("handles signed-out state, starting sign-in, and device-code handoff (copy, open safe URL, block javascript:, cancel)", async () => {
    const onStartSignIn = vi.fn();
    const onCancelSignIn = vi.fn();
    const onOpenExternalUrl = vi.fn();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });

    const { container, rerender } = mountAccount({
      session: { status: "signed_out", localOnly: false, error: "Previous attempt expired" },
      onStartSignIn,
    });

    expect(container.textContent).toContain("Not signed in");
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Previous attempt expired");

    const signInBtn = container.querySelector<HTMLButtonElement>("[data-account-sign-in]");
    act(() => {
      signInBtn?.click();
    });
    await flush();
    expect(onStartSignIn).toHaveBeenCalledTimes(1);

    // Transition to device_code signing_in handoff.
    rerender({
      session: {
        status: "signing_in",
        flow: {
          mode: "device_code",
          userCode: "GOAT-4821",
          verificationUrl: "https://example.com/device",
          expiresAt: "in 8 minutes",
        },
      },
      onCancelSignIn,
      onOpenExternalUrl,
    });

    expect(container.querySelector("[data-account-device-code]")?.textContent).toBe("GOAT-4821");
    expect(container.textContent).toContain("Expires in 8 minutes");

    // Copy code succeeds.
    const copyBtn = container.querySelector<HTMLButtonElement>("[data-account-copy-code]");
    act(() => {
      copyBtn?.click();
    });
    await flush();
    expect(writeText).toHaveBeenCalledWith("GOAT-4821");
    expect(copyBtn?.textContent).toContain("Copied");

    // Copy code failure displays inline alert.
    writeText.mockRejectedValueOnce(new Error("denied"));
    act(() => {
      copyBtn?.click();
    });
    await flush();
    expect(container.querySelector("[data-account-copy-error]")?.textContent).toContain("Could not copy");

    // Safe verification URL opens via handler.
    const openBtn = container.querySelector<HTMLButtonElement>("[data-account-open-browser]");
    expect(openBtn).not.toBeNull();
    act(() => {
      openBtn?.click();
    });
    expect(onOpenExternalUrl).toHaveBeenCalledWith("https://example.com/device");

    // Cancel sign-in invokes callback.
    const cancelBtn = container.querySelector<HTMLButtonElement>("[data-account-cancel-sign-in]");
    act(() => {
      cancelBtn?.click();
    });
    await flush();
    expect(onCancelSignIn).toHaveBeenCalledTimes(1);

    // Unsafe javascript: verification URL is blocked (button omitted).
    rerender({
      session: {
        status: "signing_in",
        flow: {
          mode: "browser",
          verificationUrl: "javascript:alert(1)",
        },
      },
      onOpenExternalUrl,
    });
    expect(container.querySelector("[data-account-sign-in-sheet]")).not.toBeNull();
    expect(container.querySelector("[data-account-open-browser]")).toBeNull();
  });

  it("opens AccountSignInSheet inline when onStartSignIn returns a flow and closes it on cancel", async () => {
    const onCancelSignIn = vi.fn();
    const onStartSignIn = vi.fn().mockResolvedValue({
      mode: "device_code" as const,
      userCode: "GOAT-9090",
      verificationUrl: "https://example.com/activate",
      expiresAt: "in 5 minutes",
    });

    const { container } = mountAccount({
      session: { status: "signed_out", localOnly: false },
      onStartSignIn,
      onCancelSignIn,
    });

    const signInBtn = container.querySelector<HTMLButtonElement>("[data-account-sign-in]");
    act(() => {
      signInBtn?.click();
    });
    await flush();

    expect(container.querySelector("[data-account-sign-in-sheet]")).not.toBeNull();
    expect(container.querySelector("[data-account-device-code]")?.textContent).toBe("GOAT-9090");

    const cancelBtn = container.querySelector<HTMLButtonElement>("[data-account-cancel-sign-in]");
    act(() => {
      cancelBtn?.click();
    });
    await flush();

    expect(onCancelSignIn).toHaveBeenCalledTimes(1);
    expect(container.querySelector("[data-account-sign-in-sheet]")).toBeNull();
    expect(container.querySelector("[data-account-sign-in]")).not.toBeNull();
  });

  it("gates local-only controls behind onContinueLocalOnly, persists only after callback resolves, supports turning off, and clears on sign-in", async () => {
    // Without onContinueLocalOnly, neither the local-only card nor toggle button is rendered.
    const readOnly = mountAccount({
      session: { status: "unavailable", localOnly: false },
    });
    expect(readOnly.container.querySelector("[data-account-local-mode-card]")).toBeNull();
    expect(readOnly.container.querySelector("[data-account-continue-local]")).toBeNull();
    expect(readOnly.container.querySelector("[data-account-machines-count]")?.textContent).toContain(
      "No host connected",
    );
    expect(readOnly.container.querySelector("[data-account-phones-count]")?.textContent).toContain(
      "No host connected",
    );

    const onContinueLocalOnly = vi
      .fn()
      .mockRejectedValueOnce(new Error("Preference rejected"))
      .mockResolvedValue(undefined);
    const onStartSignIn = vi.fn().mockResolvedValue(undefined);
    const { container, rerender } = mountAccount({
      session: { status: "signed_out", localOnly: false },
      onContinueLocalOnly,
      onStartSignIn,
    });

    // Rejecting callback must NOT write localStorage.
    const localBtn = container.querySelector<HTMLButtonElement>("[data-account-continue-local]");
    expect(localBtn).not.toBeNull();
    act(() => {
      localBtn?.click();
    });
    await flush();
    expect(localStorage.getItem(ACCOUNT_LOCAL_ONLY_STORAGE_KEY)).toBeNull();
    expect(container.querySelector("[data-account-action-error]")?.textContent).toContain("Preference rejected");

    // Resolving callback writes localStorage.
    act(() => {
      localBtn?.click();
    });
    await flush();
    expect(localStorage.getItem(ACCOUNT_LOCAL_ONLY_STORAGE_KEY)).toBe("true");
    expect(onContinueLocalOnly).toHaveBeenLastCalledWith(true);

    rerender({
      session: { status: "signed_out", localOnly: true },
      onContinueLocalOnly,
      onStartSignIn,
    });
    expect(container.textContent).toContain("Continuing without an account");
    expect(container.textContent).toContain("Active");

    // Turn off local-only mode works even independently of Sign in.
    const disableBtn = container.querySelector<HTMLButtonElement>("[data-account-disable-local]");
    expect(disableBtn).not.toBeNull();
    act(() => {
      disableBtn?.click();
    });
    await flush();
    expect(onContinueLocalOnly).toHaveBeenLastCalledWith(false);
    expect(localStorage.getItem(ACCOUNT_LOCAL_ONLY_STORAGE_KEY)).toBeNull();

    // Re-enable then switch to sign-in clears the stored local-only flag.
    writeLocalOnlyPreference(true);
    const switchBtn = container.querySelector<HTMLButtonElement>("[data-account-switch-sign-in]");
    expect(switchBtn).not.toBeNull();
    act(() => {
      switchBtn?.click();
    });
    await flush();
    expect(onStartSignIn).toHaveBeenCalledTimes(1);
    expect(localStorage.getItem(ACCOUNT_LOCAL_ONLY_STORAGE_KEY)).toBeNull();
  });

  it("renders loading, disconnected with retry + lastKnownProfile, and unavailable states", async () => {
    const onRetry = vi.fn();
    const { container, rerender } = mountAccount({
      session: { status: "loading" },
    });
    expect(container.querySelector('[role="status"]')?.textContent).toContain("Checking account status");

    rerender({
      session: {
        status: "disconnected",
        lastKnownProfile: makeProfile({ displayName: "Grace Hopper", email: "grace@example.com" }),
      },
      onRetry,
    });
    expect(container.textContent).toContain("Host disconnected");
    expect(container.querySelector("[data-account-last-known]")?.textContent).toContain("Grace Hopper");
    const retryBtn = container.querySelector<HTMLButtonElement>("[data-account-retry]");
    act(() => {
      retryBtn?.click();
    });
    await flush();
    expect(onRetry).toHaveBeenCalledTimes(1);

    rerender({
      session: { status: "unavailable", localOnly: false },
    });
    expect(container.textContent).toContain("Unavailable");
    expect(container.textContent).toContain("does not expose account sign-in yet");
  });

  it("derives live connection status, fleet machine counts, and paired phone counts from HostProvider without fabricating metrics", async () => {
    const transport = new ScriptedTransport();
    const client = new HostClient(transport, { outbox: memoryOutbox(), cache: null, demo: null });
    cleanups.push(() => client.close());

    const onOpenMachines = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root: Root = createRoot(container);
    cleanups.push(() => {
      act(() => root.unmount());
      container.remove();
    });

    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <AccountSettingsMain onOpenMachines={onOpenMachines} />
        </HostProvider>,
      );
    });

    // While connecting: loading status & honest Checking… states (never "unavailable" prematurely).
    expect(container.querySelector('[role="status"]')).not.toBeNull();
    expect(container.querySelector("[data-account-machines-count]")?.textContent).toContain("Checking…");
    expect(container.querySelector("[data-account-phones-count]")?.textContent).toContain("Checking…");

    // When closed: disconnected state.
    act(() => {
      transport.close();
    });
    await flush();
    expect(container.textContent).toContain("Host disconnected");

    // When open without session: shows honest Cloud sign-in Planned card (NOT "Unavailable" dead end!) + live This machine card.
    act(() => {
      transport.open();
    });
    await flush();
    expect(container.querySelector("[data-account-cloud-planned]")).not.toBeNull();
    expect(container.textContent).toContain("Cloud sign-in");
    expect(container.textContent).toContain("Planned");
    expect(container.textContent).not.toContain("Unavailable");
    expect(container.querySelector("[data-account-local-mode-card]")).toBeNull();
    expect(container.querySelector("[data-account-continue-local]")).toBeNull();
    expect(container.querySelector("[data-account-machine-name]")?.textContent).toBe("Local host");
    expect(container.querySelector("[data-account-machine-status]")?.textContent).toContain("Connected");

    const fleetSub = transport.sent
      .filter((f): f is Extract<ClientFrame, { type: "subscribe_fleet" }> => f.type === "subscribe_fleet")
      .at(-1);
    expect(fleetSub).toBeDefined();
    // Place remote peer at index 0 and local host at index 1 to prove findLocalFleetMachine is used.
    const fleetSnapshot: FleetSnapshot = {
      machines: [
        makeMachine("node-remote", "Linux Box", "offline", { path: "direct", lastSeenAt: "2026-12-01T11:00:00.000Z" }),
        makeMachine("node-local", "Mac Studio", "online", { path: null, lastSeenAt: null, version: "2.4.0" }),
        makeMachine("node-peer", "Work Laptop", "online", { path: "relay", lastSeenAt: "2026-12-01T11:59:00.000Z" }),
      ],
    };
    act(() => {
      if (fleetSub) {
        transport.emit({ type: "fleet", subId: fleetSub.subId, snapshot: fleetSnapshot });
      }
    });
    expect(container.querySelector("[data-account-machine-name]")?.textContent).toBe("Mac Studio");
    expect(container.querySelector("[data-account-machine-version]")?.textContent).toContain("2.4.0");
    expect(container.querySelector("[data-account-machines-count]")?.textContent).toContain("Linked machines · 3");
    expect(container.textContent).toContain("2 online right now");

    // Local machine attention states reflect on the This machine status pill.
    act(() => {
      if (fleetSub) {
        transport.emit({
          type: "fleet",
          subId: fleetSub.subId,
          snapshot: { machines: [makeMachine("node-local", "Mac Studio", "blocked")] },
        });
      }
    });
    expect(container.querySelector("[data-account-machine-status]")?.textContent).toContain("Needs attention");

    act(() => {
      if (fleetSub) {
        transport.emit({
          type: "fleet",
          subId: fleetSub.subId,
          snapshot: { machines: [makeMachine("node-local", "Mac Studio", "update_needed")] },
        });
      }
    });
    expect(container.querySelector("[data-account-machine-status]")?.textContent).toContain("Update available");

    const statusSub = transport.sent
      .filter(
        (f): f is Extract<ClientFrame, { type: "subscribe_host_status" }> =>
          f.type === "subscribe_host_status",
      )
      .at(-1);
    expect(statusSub).toBeDefined();
    const since = "2026-12-01T00:00:00.000Z";
    // First emit host_status without phones capability -> shows Device pairing unavailable.
    act(() => {
      if (statusSub) {
        transport.emit({
          type: "host_status",
          subId: statusSub.subId,
          pressure: { level: "ok", since, reasons: [], loadPerCore: 0.2, eventLoopDelayMs: null },
          disk: { level: "ok", since, availableBytes: 80 * 2 ** 30, totalBytes: 256 * 2 ** 30 },
          admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
        });
      }
    });
    expect(container.querySelector("[data-account-phones-count]")?.textContent).toContain(
      "Device pairing unavailable on this host",
    );

    // Then emit host_status with phones capability -> Checking… until phones frame arrives, then 2 devices.
    act(() => {
      if (statusSub) {
        transport.emit({
          type: "host_status",
          subId: statusSub.subId,
          pressure: { level: "ok", since, reasons: [], loadPerCore: 0.2, eventLoopDelayMs: null },
          disk: { level: "ok", since, availableBytes: 80 * 2 ** 30, totalBytes: 256 * 2 ** 30 },
          admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
          phones: { max: 5 },
        });
      }
    });

    const phonesSub = transport.sent
      .filter((f): f is Extract<ClientFrame, { type: "subscribe_phones" }> => f.type === "subscribe_phones")
      .at(-1);
    expect(phonesSub).toBeDefined();
    const phoneRows: PhoneRow[] = [
      { id: "ph-1", name: "Pixel", platform: "Android", pairedAt: since, connected: true },
      { id: "ph-2", name: "iPhone", platform: "iOS", pairedAt: since, connected: false },
    ];
    act(() => {
      if (phonesSub) {
        transport.emit({ type: "phones", subId: phonesSub.subId, phones: phoneRows });
      }
    });
    expect(container.querySelector("[data-account-phones-count]")?.textContent).toContain("Paired devices · 2");

    // Manage machines button navigates via onOpenMachines.
    const openMachinesBtn = container.querySelector<HTMLButtonElement>("[data-account-open-machines]");
    expect(openMachinesBtn).not.toBeNull();
    act(() => {
      openMachinesBtn?.click();
    });
    expect(onOpenMachines).toHaveBeenCalledTimes(1);
  });

  it("renders honest Local mode + Cloud sign-in Planned state without dead buttons when mounted standalone", () => {
    const { container } = mountAccount({ cloudAuthEnabled: false });

    expect(container.querySelector("[data-account-machine-card]")).not.toBeNull();
    expect(container.querySelector("[data-account-machine-name]")?.textContent).toBe("Local mode");
    expect(container.querySelector("[data-account-machine-status]")?.textContent).toContain("Local mode");
    expect(container.querySelector("[data-account-cloud-planned]")).not.toBeNull();
    expect(container.textContent).toContain("Cloud sign-in");
    expect(container.textContent).toContain("Planned");
    expect(container.textContent).not.toContain("Unavailable");
    expect(container.querySelectorAll("button").length).toBe(0);
  });

  it("localizes cleanly in Korean and keeps interactive buttons keyboard-focusable", () => {
    setWebLocaleForTest("ko");
    const { container, rerender } = mountAccount({
      session: { status: "signed_in", profile: makeProfile() },
      linkedMachinesCount: 1,
      onlineMachinesCount: 1,
      linkedDevicesCount: 1,
      onSignOut: vi.fn(),
      onOpenMachines: vi.fn(),
    });

    expect(container.querySelector("h1")?.textContent).toBe("계정");
    expect(container.textContent).toContain("이 기기");
    expect(container.textContent).toContain("로그인됨");
    expect(container.textContent).toContain("연결된 기기 · 1");
    expect(container.textContent).toContain("페어링된 기기 · 1");
    expect(container.textContent).toContain("플릿 열기");

    const buttons = Array.from(container.querySelectorAll<HTMLButtonElement>("button"));
    expect(buttons.length).toBeGreaterThanOrEqual(2);
    for (const button of buttons) {
      expect(button.type).toBe("button");
      expect(button.tabIndex).toBeGreaterThanOrEqual(0);
    }

    rerender({ cloudAuthEnabled: false, onOpenMachines: vi.fn() });
    expect(container.textContent).toContain("클라우드 로그인");
    expect(container.textContent).toContain("예정됨");
  });
});
describe("Settings > Account Google sign-in on a phone or plain browser (popup blockers)", () => {
  type FakeTab = { closed: boolean; opener: unknown; location: { replace: ReturnType<typeof vi.fn> }; close: ReturnType<typeof vi.fn> };
  const fakeTab = (): FakeTab => {
    const tab: FakeTab = { closed: false, opener: window, location: { replace: vi.fn() }, close: vi.fn(() => { tab.closed = true; }) };
    return tab;
  };
  const DEVICE_URL = "https://auth.trygoat.ai/device?code=PHON-1234";
  const loginBody = { provider: "google", deviceCode: "dev_phone", userCode: "PHON-1234", verificationUri: DEVICE_URL, expiresAtMs: Date.now() + 600_000, intervalSec: 5 };
  const anonymousStatus = { authenticated: false, authGateRequired: true, status: "anonymous", loginUrl: "https://auth.trygoat.ai", providers: { google: "enabled", github: "disabled" }, account: null, earlyAccess: null };
  const jsonResponse = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
  const signedOutSnapshot = () => ({ ...buildFakeAccountSnapshot("auth-gate"), fakeMode: null });

  function liveStore(login: () => Promise<Response>) {
    const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
      const pathname = new URL(typeof input === "string" ? input : input.toString()).pathname;
      if (pathname === "/api/account/login") return login();
      if (pathname === "/api/account/login/complete") return jsonResponse({ error: "authorization_pending" }, 428);
      return jsonResponse(anonymousStatus);
    });
    // A phone reaches the host over its LAN or Tailscale address, never loopback.
    __resetCloudAccountStoreForTests({ snapshot: signedOutSnapshot(), config: { baseUrl: "http://100.101.102.103:4193", token: "tok" }, fetchImpl: fetchMock });
  }
  async function settle() {
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0)); // discipline-allow: test-fixed-sleep zero-delay yield so the mocked fetch's answer reaches React, no fake child
    });
  }

  afterEach(() => {
    __resetCloudAccountStoreForTests({ config: null });
    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  });

  it("reserves the sign-in tab inside the tap, before the host answers, then points it at the sign-in page", async () => {
    let answer: (r: Response) => void = () => {};
    liveStore(() => new Promise<Response>((resolve) => { answer = resolve; }));
    const tab = fakeTab();
    const opened: unknown[][] = [];
    vi.spyOn(window, "open").mockImplementation((...args: unknown[]) => { opened.push(args); return tab as unknown as Window; });
    const { container } = mountAccount({ cloudAuthEnabled: true });
    const signInBtn = container.querySelector<HTMLButtonElement>("[data-account-sign-in]");
    expect(signInBtn).not.toBeNull();
    act(() => signInBtn!.click());
    expect(opened, "a mobile browser only allows a new tab during the tap itself").toHaveLength(1);
    await act(async () => {
      answer(jsonResponse(loginBody));
      await new Promise((r) => setTimeout(r, 0)); // discipline-allow: test-fixed-sleep zero-delay yield so the mocked fetch's answer reaches React, no fake child
    });
    expect(opened).toHaveLength(1);
    expect(tab.opener, "the sign-in page cannot reach back into GOAT").toBeNull();
    expect(tab.location.replace).toHaveBeenCalledWith(DEVICE_URL);
    expect(container.querySelector("[data-account-device-code]")?.textContent).toBe("PHON-1234");
    expect(container.querySelector("[data-account-open-browser]"), "the sheet still offers the page if the tab was closed").not.toBeNull();
  });

  it("closes the reserved tab and says why when the page has no host to ask", async () => {
    __resetCloudAccountStoreForTests({ snapshot: signedOutSnapshot(), config: null });
    const tab = fakeTab();
    vi.spyOn(window, "open").mockImplementation(() => tab as unknown as Window);
    const { container } = mountAccount({ cloudAuthEnabled: true });
    act(() => container.querySelector<HTMLButtonElement>("[data-account-sign-in]")!.click());
    await settle();
    expect(tab.close).toHaveBeenCalled();
    expect(container.textContent).toContain("Sign-in can't start: this page isn't connected to a GOAT host. Reload the page and try again.");
  });

  it("shows the host's error and closes the reserved tab when sign-in cannot start", async () => {
    liveStore(async () => jsonResponse({ error: "login service unavailable" }, 503));
    writeLocalOnlyPreference(true);
    const tab = fakeTab();
    vi.spyOn(window, "open").mockImplementation(() => tab as unknown as Window);
    const { container } = mountAccount({ cloudAuthEnabled: true });
    act(() => container.querySelector<HTMLButtonElement>("[data-account-sign-in]")!.click());
    await settle();
    expect(tab.close).toHaveBeenCalled();
    expect(tab.location.replace).not.toHaveBeenCalled();
    expect(container.textContent?.split("login service unavailable").length, "the host's error shows once").toBe(2);
    expect(readLocalOnlyPreference(), "a sign-in that never started keeps the local-only choice").toBe(true);
    expect(container.querySelector<HTMLButtonElement>("[data-account-sign-in]")?.disabled, "the person can try again").toBe(false);
  });

  it("keeps the desktop app's opener: no tab is reserved when an opener hook is given", async () => {
    liveStore(async () => jsonResponse(loginBody));
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    const onOpenExternalUrl = vi.fn();
    const { container } = mountAccount({ cloudAuthEnabled: true, onOpenExternalUrl });
    act(() => container.querySelector<HTMLButtonElement>("[data-account-sign-in]")!.click());
    await settle();
    expect(windowOpen).not.toHaveBeenCalled();
    expect(onOpenExternalUrl).toHaveBeenCalledWith(DEVICE_URL);
  });

  const BLOCKED_NOTICE = "Your browser didn't open the sign-in page. Tap Open sign-in page to continue.";

  it("opens the system browser through the desktop app's own opener, as Settings mounts it in production", async () => {
    liveStore(async () => jsonResponse(loginBody));
    const openExternal = vi.fn(async (_url: string) => true);
    (window as { goat2Desktop?: unknown }).goat2Desktop = { openExternal };
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = mountAccount({ cloudAuthEnabled: true });
    act(() => container.querySelector<HTMLButtonElement>("[data-account-sign-in]")!.click());
    await settle();
    expect(windowOpen, "the desktop app never reserves a browser tab").not.toHaveBeenCalled();
    expect(openExternal.mock.calls).toEqual([[DEVICE_URL]]);
    expect(container.textContent).not.toContain(BLOCKED_NOTICE);
  });

  it("says so on the code sheet when the desktop app could not open the browser", async () => {
    liveStore(async () => jsonResponse(loginBody));
    (window as { goat2Desktop?: unknown }).goat2Desktop = { openExternal: vi.fn(async (_url: string) => false) };
    const { container } = mountAccount({ cloudAuthEnabled: true });
    act(() => container.querySelector<HTMLButtonElement>("[data-account-sign-in]")!.click());
    await settle();
    expect(container.querySelector("[data-account-sign-in-error]")?.textContent).toBe(BLOCKED_NOTICE);
    expect(container.querySelector("[data-account-open-browser]")).not.toBeNull();
  });

  it("says so on the code sheet when a phone browser blocked the tab", async () => {
    liveStore(async () => jsonResponse(loginBody));
    vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = mountAccount({ cloudAuthEnabled: true });
    act(() => container.querySelector<HTMLButtonElement>("[data-account-sign-in]")!.click());
    await settle();
    expect(container.querySelector("[data-account-device-code]")?.textContent).toBe("PHON-1234");
    expect(container.querySelector("[data-account-sign-in-error]")?.textContent).toBe(BLOCKED_NOTICE);
  });

  it("drops the blocked warning once Open sign-in page opens the tab, keeping the pending sign-in (#5539)", async () => {
    liveStore(async () => jsonResponse(loginBody));
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = mountAccount({ cloudAuthEnabled: true });
    act(() => container.querySelector<HTMLButtonElement>("[data-account-sign-in]")!.click());
    await settle();
    expect(container.querySelector("[data-account-sign-in-error]")?.textContent).toBe(BLOCKED_NOTICE);

    const tab = fakeTab();
    windowOpen.mockImplementation(() => tab as unknown as Window);
    act(() => container.querySelector<HTMLButtonElement>("[data-account-open-browser]")!.click());
    await settle();
    expect(container.textContent).not.toContain(BLOCKED_NOTICE);
    expect(tab.opener, "the sign-in page cannot reach back into GOAT").toBeNull();
    expect(tab.location.replace).toHaveBeenCalledWith(DEVICE_URL);
    expect(container.querySelector("[data-account-device-code]")?.textContent, "sign-in is still pending").toBe("PHON-1234");
    expect(container.querySelector("[data-account-cancel-sign-in]"), "the person can still cancel").not.toBeNull();
  });

  it("keeps the blocked warning when the browser refuses the retry too (#5539)", async () => {
    liveStore(async () => jsonResponse(loginBody));
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = mountAccount({ cloudAuthEnabled: true });
    act(() => container.querySelector<HTMLButtonElement>("[data-account-sign-in]")!.click());
    await settle();
    act(() => container.querySelector<HTMLButtonElement>("[data-account-open-browser]")!.click());
    await settle();
    expect(windowOpen).toHaveBeenCalledTimes(2);
    expect(container.querySelector("[data-account-sign-in-error]")?.textContent).toBe(BLOCKED_NOTICE);
  });

  it("clears the desktop warning when the OS opens the page on retry, and keeps it while the OS refuses (#5539)", async () => {
    liveStore(async () => jsonResponse(loginBody));
    const openExternal = vi.fn(async (_url: string) => false);
    (window as { goat2Desktop?: unknown }).goat2Desktop = { openExternal };
    const windowOpen = vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = mountAccount({ cloudAuthEnabled: true });
    act(() => container.querySelector<HTMLButtonElement>("[data-account-sign-in]")!.click());
    await settle();
    expect(container.querySelector("[data-account-sign-in-error]")?.textContent).toBe(BLOCKED_NOTICE);

    act(() => container.querySelector<HTMLButtonElement>("[data-account-open-browser]")!.click());
    await settle();
    expect(container.querySelector("[data-account-sign-in-error]")?.textContent, "the OS refused again").toBe(BLOCKED_NOTICE);

    openExternal.mockImplementation(async () => true);
    act(() => container.querySelector<HTMLButtonElement>("[data-account-open-browser]")!.click());
    await settle();
    expect(container.textContent).not.toContain(BLOCKED_NOTICE);
    expect(openExternal.mock.calls).toEqual([[DEVICE_URL], [DEVICE_URL], [DEVICE_URL]]);
    expect(windowOpen, "the desktop app never falls back to a browser tab").not.toHaveBeenCalled();
    expect(container.querySelector("[data-account-device-code]")?.textContent).toBe("PHON-1234");
  });

  it("ignores a slow refusal from an earlier tap once a later tap opened the page (#5539)", async () => {
    liveStore(async () => jsonResponse(loginBody));
    const answers: Array<(opened: boolean) => void> = [];
    const openExternal = vi.fn(
      (_url: string) =>
        new Promise<boolean>((resolve) => {
          answers.push(resolve);
        }),
    );
    (window as { goat2Desktop?: unknown }).goat2Desktop = { openExternal };
    const { container } = mountAccount({ cloudAuthEnabled: true });
    act(() => container.querySelector<HTMLButtonElement>("[data-account-sign-in]")!.click());
    await settle();
    await act(async () => answers.shift()!(false));
    await settle();
    expect(container.querySelector("[data-account-sign-in-error]")?.textContent).toBe(BLOCKED_NOTICE);

    // Two quick taps: the first OS answer (a refusal) arrives after the second (opened).
    act(() => container.querySelector<HTMLButtonElement>("[data-account-open-browser]")!.click());
    act(() => container.querySelector<HTMLButtonElement>("[data-account-open-browser]")!.click());
    const [first, second] = [answers.shift()!, answers.shift()!];
    await act(async () => second(true));
    await act(async () => first(false));
    await settle();
    expect(container.textContent).not.toContain(BLOCKED_NOTICE);
  });

  it("signs in again from a refused mesh join through the same tap path, and says why when it cannot", async () => {
    const base = buildFakeAccountSnapshot("auth-gate-mesh-pending");
    const meshJoin = { ...base.data!.meshJoin!, state: "refused" as const, requiresSignIn: true, canRetry: true, reason: null };
    __resetCloudAccountStoreForTests({ snapshot: { ...base, fakeMode: null, data: { ...base.data!, meshJoin } }, config: null });
    const tab = fakeTab();
    vi.spyOn(window, "open").mockImplementation(() => tab as unknown as Window);
    const { container } = mountAccount({ cloudAuthEnabled: true });
    const retry = container.querySelector<HTMLButtonElement>("[data-mesh-join-retry-signin]");
    expect(retry).not.toBeNull();
    act(() => retry!.click());
    expect(window.open, "the retry reserves the tab inside the tap too").toHaveBeenCalledTimes(1);
    await settle();
    expect(tab.close).toHaveBeenCalled();
    expect(container.textContent).toContain("Sign-in can't start: this page isn't connected to a GOAT host. Reload the page and try again.");
  });
});

describe("Settings > Account when the device code expires (#5612)", () => {
  it("shows Code expired instead of Signing in and restarts sign-in from the sheet", async () => {
    const onStartSignIn = vi.fn();
    const onCancelSignIn = vi.fn();
    const flow = { mode: "device_code" as const, userCode: "GOAT-4821", verificationUrl: "https://example.com/device", expiresAt: "in 8 minutes" };
    const { container, rerender } = mountAccount({ session: { status: "signing_in", flow }, onStartSignIn, onCancelSignIn });
    expect(container.textContent).toContain("Signing in…");
    expect(container.querySelector("[data-account-restart-sign-in]")).toBeNull();

    rerender({ session: { status: "signing_in", flow: { ...flow, expired: true } }, onStartSignIn, onCancelSignIn });
    expect(container.textContent).not.toContain("Signing in…");
    expect(container.querySelector("[data-account-profile-card]")?.textContent).toContain("Code expired");
    expect(container.querySelector("[data-account-device-code]")).toBeNull();
    act(() => container.querySelector<HTMLButtonElement>("[data-account-restart-sign-in]")?.click());
    await flush();
    expect(onStartSignIn).toHaveBeenCalledTimes(1);
  });
});

describe("Settings > Account restarts an expired code through the live store (#5612, C-gate)", () => {
  const jsonResponse = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
  const anonymousStatus = { authenticated: false, authGateRequired: true, status: "anonymous", loginUrl: "https://auth.trygoat.ai", providers: { google: "enabled", github: "enabled" }, account: null, earlyAccess: null };
  const expiredGithub = { provider: "github" as const, deviceCode: "dev_old", userCode: "OLD1-CODE", verificationUri: "https://auth.trygoat.ai/device?code=OLD1-CODE", expiresAtMs: Date.now() - 60_000, intervalSec: 5 };
  const loginBodies: unknown[] = [];

  function liveStore(login: () => Response) {
    loginBodies.length = 0;
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const pathname = new URL(typeof input === "string" ? input : input.toString()).pathname;
      if (pathname === "/api/account/login") {
        loginBodies.push(JSON.parse(String(init?.body ?? "{}")));
        return login();
      }
      if (pathname === "/api/account/login/complete") return jsonResponse({ error: "authorization_pending" }, 428);
      return jsonResponse(anonymousStatus);
    });
    __resetCloudAccountStoreForTests({
      snapshot: { ...buildFakeAccountSnapshot("auth-gate"), fakeMode: null, pendingLogin: expiredGithub, loginExpired: true },
      config: { baseUrl: "http://127.0.0.1:4193", token: "tok" },
      fetchImpl: fetchMock,
    });
  }
  async function settle() {
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0)); // discipline-allow: test-fixed-sleep zero-delay yield so the mocked fetch's answer reaches React, no fake child
    });
  }

  afterEach(() => {
    __resetCloudAccountStoreForTests({ config: null });
  });

  it("asks for a new code from the provider the expired one was for", async () => {
    liveStore(() => jsonResponse({ provider: "github", deviceCode: "dev_new", userCode: "NEW2-CODE", verificationUri: "https://auth.trygoat.ai/device?code=NEW2-CODE", expiresAtMs: Date.now() + 600_000, intervalSec: 5 }));
    vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = mountAccount({ cloudAuthEnabled: true });
    expect(container.querySelector("[data-account-code-expired]")).not.toBeNull();
    act(() => container.querySelector<HTMLButtonElement>("[data-account-restart-sign-in]")!.click());
    await settle();
    expect(loginBodies).toEqual([expect.objectContaining({ provider: "github" })]);
    expect(container.querySelector("[data-account-device-code]")?.textContent).toBe("NEW2-CODE");
    expect(container.querySelector("[data-account-code-expired]")).toBeNull();
  });

  it("keeps the expired state and says why when the new code cannot start", async () => {
    liveStore(() => jsonResponse({ error: "rate_limited", message: "Too many sign-in attempts. Try again in 42 seconds." }, 429));
    vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = mountAccount({ cloudAuthEnabled: true });
    act(() => container.querySelector<HTMLButtonElement>("[data-account-restart-sign-in]")!.click());
    await settle();
    expect(loginBodies).toHaveLength(1);
    expect(container.querySelector("[data-account-code-expired]"), "the dead code came back as Signing in").not.toBeNull();
    expect(container.querySelector("[data-account-device-code]")).toBeNull();
    expect(container.textContent).toContain("Too many sign-in attempts. Try again in 42 seconds.");
    expect(container.querySelector("[data-account-restart-sign-in]")).not.toBeNull();
  });
});
