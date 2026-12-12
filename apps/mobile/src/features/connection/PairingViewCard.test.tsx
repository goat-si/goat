// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import type { PairingView } from "../../connection/penPairing";
import type { PenMachine } from "../../connection/penMachines";

const { Children, device } = vi.hoisted(() => ({
  Children: ({ children }: { children?: ReactNode }) => <>{children}</>,
  device: {
    os: "ios" as "ios" | "android",
    appStateListeners: new Set<(state: string) => void>(),
  },
}));

vi.mock("react-native", () => ({
  ActivityIndicator: () => <span data-testid="spinner">Loading</span>,
  AppState: {
    addEventListener: (_event: string, listener: (state: string) => void) => {
      device.appStateListeners.add(listener);
      return { remove: () => device.appStateListeners.delete(listener) };
    },
  },
  Platform: {
    get OS() {
      return device.os;
    },
  },
  View: Children,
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
    <button aria-label={accessibilityLabel} disabled={disabled} onClick={onPress}>
      {children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span data-testid="spinner">Loading</span>,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  AppTextInput: (props: {
    accessibilityLabel?: string;
    placeholder?: string;
    value?: string;
    maxLength?: number;
    keyboardType?: string;
    onChangeText?: (value: string) => void;
  }) => (
    <input
      aria-label={props.accessibilityLabel ?? props.placeholder}
      placeholder={props.placeholder}
      value={props.value ?? ""}
      maxLength={props.maxLength}
      data-keyboard-type={props.keyboardType}
      onInput={(event) => props.onChangeText?.(event.currentTarget.value)}
    />
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: ({ name }: { name: string }) => <span data-symbol={name} />,
}));

import {
  formatPairingCode,
  PairedPenMachinesSection,
  PairingViewCard,
  type PenIdentityState,
} from "./PairingViewCard";

function render(element: ReactNode) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(element));
  return {
    container,
    rerender(next: ReactNode) {
      act(() => root.render(next));
    },
    [Symbol.dispose]() {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    },
  };
}

function setInputValue(input: HTMLInputElement, value: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

describe("formatPairingCode", () => {
  it("formats a 6-digit code with a center space", () => {
    expect(formatPairingCode("482917")).toBe("482 917");
    expect(formatPairingCode(" 001234 ")).toBe("001 234");
  });

  it("returns non-6-digit codes trimmed unchanged", () => {
    expect(formatPairingCode(" 1234 ")).toBe("1234");
    expect(formatPairingCode("abc")).toBe("abc");
  });
});

describe("PairingViewCard", () => {
  it("renders nothing when view and error are both null", () => {
    using rendered = render(<PairingViewCard view={null} error={null} />);
    expect(rendered.container.innerHTML).toBe("");
  });

  it("renders nothing for superseded views", () => {
    using rendered = render(<PairingViewCard view={{ tag: "superseded" }} error={null} />);
    expect(rendered.container.innerHTML).toBe("");
  });

  it("renders error card when view is null and error is set", () => {
    const onScanAgain = vi.fn();
    using rendered = render(
      <PairingViewCard view={null} error="Pen pairing already in progress" onScanAgain={onScanAgain} />,
    );
    expect(rendered.container.textContent).toContain("Pen pairing already in progress");
    const button = Array.from(rendered.container.querySelectorAll("button")).find((el) =>
      el.textContent?.includes("Scan again"),
    );
    expect(button).toBeDefined();
    act(() => button?.click());
    expect(onScanAgain).toHaveBeenCalledOnce();
  });

  it("renders dialling state for new pairing and key replacement", () => {
    using rendered = render(
      <PairingViewCard view={{ tag: "dialling", replacing: false }} error={null} />,
    );
    expect(rendered.container.querySelector('[data-testid="spinner"]')).not.toBeNull();
    expect(rendered.container.textContent).toContain("Connecting to machine…");

    rendered.rerender(<PairingViewCard view={{ tag: "dialling", replacing: true }} error={null} />);
    expect(rendered.container.textContent).toContain("Replacing existing phone key…");
  });

  it("renders requesting state with spinner", () => {
    using rendered = render(<PairingViewCard view={{ tag: "requesting" }} error={null} />);
    expect(rendered.container.querySelector('[data-testid="spinner"]')).not.toBeNull();
    expect(rendered.container.textContent).toContain("Sending pairing request…");
  });

  it("renders code state with formatted 6-digit code and local match/mismatch verification", () => {
    function Harness() {
      const [codeInput, setCodeInput] = useState("");
      return (
        <PairingViewCard
          view={{ tag: "code", code: "482917" }}
          error={null}
          codeInput={codeInput}
          onChangeCodeInput={setCodeInput}
        />
      );
    }

    using rendered = render(<Harness />);
    expect(rendered.container.textContent).toContain("482 917");
    expect(rendered.container.textContent).toContain(
      "Confirm this 6-digit code matches GOAT Desktop, then approve on your computer.",
    );

    const input = rendered.container.querySelector<HTMLInputElement>(
      'input[placeholder="Enter 6-digit code to verify"]',
    );
    expect(input).not.toBeNull();
    expect(input?.getAttribute("data-keyboard-type")).toBe("number-pad");
    expect(input?.maxLength).toBe(6);

    setInputValue(input!, "482917");
    expect(rendered.container.textContent).toContain("Codes match. Approve on GOAT Desktop.");

    setInputValue(input!, "111222");
    expect(rendered.container.textContent).toContain(
      "Code does not match. Decline on GOAT Desktop.",
    );
  });

  it("renders checking state with spinner", () => {
    using rendered = render(
      <PairingViewCard view={{ tag: "checking", until: Date.now() + 60_000 }} error={null} />,
    );
    expect(rendered.container.querySelector('[data-testid="spinner"]')).not.toBeNull();
    expect(rendered.container.textContent).toContain("Checking pairing status…");
  });

  it.each<[PenIdentityState, string]>([
    ["identifying", "Finishing machine setup…"],
    ["completed", "Ready to connect"],
    ["pending", "Paired. Will finish naming on next connection."],
    ["refused", "Machine refused this key. Scan the QR code again."],
  ])("renders paired state with %s identity status and Done button", (identityState, expectedCopy) => {
    const onDone = vi.fn();
    using rendered = render(
      <PairingViewCard
        view={{ tag: "paired", deviceId: "dev-1" }}
        error={null}
        identityState={identityState}
        onDone={onDone}
      />,
    );
    expect(rendered.container.textContent).toContain("Machine paired");
    expect(rendered.container.textContent).toContain(expectedCopy);
    const doneButton = Array.from(rendered.container.querySelectorAll("button")).find((el) =>
      el.textContent?.includes("Done"),
    );
    expect(doneButton).toBeDefined();
    act(() => doneButton?.click());
    expect(onDone).toHaveBeenCalledOnce();
  });

  it.each<[string, string]>([
    ["mismatch", "Verification codes did not match."],
    ["declined", "Pairing was declined on the machine."],
    ["expired", "This pairing code expired. Show a new QR on your machine."],
    ["full", "This machine already has the maximum number of paired phones."],
    ["custom server refusal", "custom server refusal"],
  ])("maps refused reason %s to calm copy with Scan again button", (reason, expectedText) => {
    const onScanAgain = vi.fn();
    using rendered = render(
      <PairingViewCard
        view={{ tag: "refused", reason }}
        error={null}
        onScanAgain={onScanAgain}
      />,
    );
    expect(rendered.container.textContent).toContain(expectedText);
    const button = Array.from(rendered.container.querySelectorAll("button")).find((el) =>
      el.textContent?.includes("Scan again"),
    );
    act(() => button?.click());
    expect(onScanAgain).toHaveBeenCalledOnce();
  });

  it("renders not-paired, not-confirmed, connect-once, pending-unresolved, replacement-pending, and discarded views", () => {
    const onScanAgain = vi.fn();
    const cases: Array<[PairingView, string, boolean]> = [
      [
        { tag: "not-paired", reason: "could not reach the server for pairing" },
        "Could not reach the machine for pairing.",
        true,
      ],
      [{ tag: "not-confirmed" }, "Pairing was not confirmed in time.", true],
      [{ tag: "connect-once" }, "Open a connection to this machine once before pairing again.", false],
      [{ tag: "pending-unresolved", nodeId: "test-node" }, "An earlier pairing attempt is still pending for this machine.", false],
      [{ tag: "replacement-pending" }, "Connect once with your new phone key before replacing it again.", false],
      [{ tag: "discarded" }, "Pairing attempt was cancelled.", true],
    ];

    for (const [view, expectedText, hasScanAgain] of cases) {
      onScanAgain.mockClear();
      using rendered = render(
        <PairingViewCard view={view} error={null} onScanAgain={onScanAgain} />,
      );
      expect(rendered.container.textContent).toContain(expectedText);
      const scanAgain = Array.from(rendered.container.querySelectorAll("button")).find((el) =>
        el.textContent?.includes("Scan again"),
      );
      if (hasScanAgain) {
        expect(scanAgain).toBeDefined();
        act(() => scanAgain?.click());
        expect(onScanAgain).toHaveBeenCalledOnce();
      } else {
        expect(scanAgain).toBeUndefined();
      }
    }
  });

  it("preserves the 6-digit SAS code while checking and exposes cancel/discard/Local Network/notification recovery actions", () => {
    const onCancel = vi.fn();
    const onDiscard = vi.fn();
    const onOpenSettings = vi.fn();
    const onEnableNotifications = vi.fn();

    using checkingView = render(
      <PairingViewCard
        view={{ tag: "checking", until: Date.now() + 60_000 }}
        error={null}
        lastPairingCode="482917"
        networkNotice="Network switched. Checking connection with GOAT Desktop…"
        onCancelPairing={onCancel}
      />,
    );
    expect(checkingView.container.textContent).toContain("482 917");
    expect(checkingView.container.textContent).toContain("Network switched");
    const cancelBtn = Array.from(checkingView.container.querySelectorAll("button")).find((el) =>
      el.textContent?.includes("Cancel pairing"),
    );
    expect(cancelBtn).toBeDefined();
    act(() => cancelBtn?.click());
    expect(onCancel).toHaveBeenCalledOnce();

    using lanView = render(
      <PairingViewCard
        view={{
          tag: "not-paired",
          reason:
            "Can't reach this machine. Check the phone is on the same network as the machine, or turn on Tailscale on both and pair again.",
        }}
        error={null}
        onOpenSettings={onOpenSettings}
      />,
    );
    expect(lanView.container.textContent).toContain("Local Network");
    const settingsBtn = Array.from(lanView.container.querySelectorAll("button")).find((el) =>
      el.textContent?.includes("Open Settings"),
    );
    expect(settingsBtn).toBeDefined();
    act(() => settingsBtn?.click());
    expect(onOpenSettings).toHaveBeenCalledOnce();

    using pendingView = render(
      <PairingViewCard
        view={{ tag: "pending-unresolved", nodeId: "test-node" }}
        error={null}
        onDiscardPending={onDiscard}
      />,
    );
    const discardBtn = Array.from(pendingView.container.querySelectorAll("button")).find((el) =>
      el.textContent?.includes("Discard and scan again"),
    );
    expect(discardBtn).toBeDefined();
    act(() => discardBtn?.click());
    expect(onDiscard).toHaveBeenCalledOnce();

    using pairedView = render(
      <PairingViewCard
        view={{ tag: "paired", deviceId: "dev-1" }}
        error={null}
        identityState="completed"
        notificationStatus="disabled"
        onEnableNotifications={onEnableNotifications}
      />,
    );
    expect(pairedView.container.textContent).toContain("Notifications are off");
    const notifBtn = Array.from(pairedView.container.querySelectorAll("button")).find((el) =>
      el.textContent?.includes("Enable notifications"),
    );
    expect(notifBtn).toBeDefined();
    act(() => notifBtn?.click());
    expect(onEnableNotifications).toHaveBeenCalledOnce();
  });
});

describe("PairingViewCard verification code privacy on Android (#5667)", () => {
  const CODE_VIEW = { tag: "code", code: "482917" } as const;

  function stubSecureWindow(setSecureWindow: (active: boolean) => Promise<void>) {
    device.os = "android";
    vi.stubGlobal("expo", { modules: { GoatNativeControls: { setSecureWindow } } });
    return () => {
      device.os = "ios";
      device.appStateListeners.clear();
    };
  }

  async function settle() {
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });
  }

  it("masks the code until the secure window is on, keeps it through checking, and releases it once paired", async () => {
    const flagSet = Promise.withResolvers<void>();
    const setSecureWindow = vi.fn((active: boolean) => (active ? flagSet.promise : Promise.resolve()));
    const restore = stubSecureWindow(setSecureWindow);
    try {
      using rendered = render(<PairingViewCard view={CODE_VIEW} error={null} />);
      vi.stubGlobal("expo", { modules: { GoatNativeControls: { setSecureWindow } } });
      await settle();
      expect(setSecureWindow).toHaveBeenCalledWith(true);
      expect(rendered.container.textContent).not.toContain("482 917");
      expect(rendered.container.textContent).not.toContain("482917");

      flagSet.resolve();
      await settle();
      expect(rendered.container.textContent).toContain("482 917");

      // The code stays on screen while pairing is checked: still protected, never re-requested.
      rendered.rerender(
        <PairingViewCard view={{ tag: "checking", until: Date.now() + 60_000 }} lastPairingCode="482917" error={null} />,
      );
      await settle();
      expect(rendered.container.textContent).toContain("482 917");
      expect(setSecureWindow.mock.calls).toEqual([[true]]);

      rendered.rerender(<PairingViewCard view={{ tag: "paired", deviceId: "dev-1" }} error={null} />);
      await settle();
      expect(setSecureWindow.mock.calls).toEqual([[true], [false]]);
    } finally {
      restore();
    }
  });

  it("keeps the code hidden when the secure window is refused, and retries when GOAT is back in front", async () => {
    let refuse = true;
    const setSecureWindow = vi.fn((active: boolean) =>
      active && refuse ? Promise.reject(new Error("The app is not active.")) : Promise.resolve(),
    );
    const restore = stubSecureWindow(setSecureWindow);
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      using rendered = render(<PairingViewCard view={CODE_VIEW} error={null} />);
      vi.stubGlobal("expo", { modules: { GoatNativeControls: { setSecureWindow } } });
      await settle();
      expect(rendered.container.textContent).not.toContain("482 917");

      refuse = false;
      act(() => {
        for (const listener of [...device.appStateListeners]) listener("active");
      });
      await settle();
      expect(rendered.container.textContent).toContain("482 917");
      expect(setSecureWindow.mock.calls.filter(([active]) => active)).toHaveLength(2);
    } finally {
      warn.mockRestore();
      restore();
    }
  });

  it("releases the secure window when the card goes away with the code on it", async () => {
    const setSecureWindow = vi.fn(async (_active: boolean) => {});
    const restore = stubSecureWindow(setSecureWindow);
    try {
      {
        using rendered = render(<PairingViewCard view={CODE_VIEW} error={null} />);
        vi.stubGlobal("expo", { modules: { GoatNativeControls: { setSecureWindow } } });
        await settle();
        expect(rendered.container.textContent).toContain("482 917");
      }
      await Promise.resolve();
      await Promise.resolve();
      expect(setSecureWindow.mock.calls).toEqual([[true], [false]]);
    } finally {
      restore();
    }
  });

  it("shows the code at once and never touches the window flag on iOS", async () => {
    const setSecureWindow = vi.fn(async (_active: boolean) => {});
    using rendered = render(<PairingViewCard view={CODE_VIEW} error={null} />);
    vi.stubGlobal("expo", { modules: { GoatNativeControls: { setSecureWindow } } });
    rendered.rerender(<PairingViewCard view={CODE_VIEW} error={null} lastPairingCode="482917" />);
    await settle();
    expect(rendered.container.textContent).toContain("482 917");
    expect(setSecureWindow).not.toHaveBeenCalled();
  });
});

describe("PairedPenMachinesSection", () => {
  const readyMachine: PenMachine = {
    nodeId: "node-ready-111111111111111",
    noisePub: "pub1",
    relays: ["wss://relay.example"],
    phoneKeyRef: "goat.pen.key.1",
    pairedAt: 1_700_000_000_000,
    environmentId: "env-1",
    label: "Mac Studio",
  };
  const pendingMachine: PenMachine = {
    nodeId: "node-pending-2222222222222",
    noisePub: "pub2",
    relays: ["wss://relay.example"],
    phoneKeyRef: "goat.pen.key.2",
    pairedAt: 1_700_000_000_000,
  };
  const refusedMachine: PenMachine = {
    nodeId: "node-refused-3333333333333",
    noisePub: "pub3",
    relays: ["wss://relay.example"],
    phoneKeyRef: "goat.pen.key.3",
    pairedAt: 1_700_000_000_000,
    label: "Old Laptop",
    refusedAt: 1_700_000_100_000,
  };

  it("renders nothing when empty and not loading or errored", () => {
    using rendered = render(<PairedPenMachinesSection machines={[]} />);
    expect(rendered.container.innerHTML).toBe("");
  });

  it("renders loading and error states calmly", () => {
    using rendered = render(<PairedPenMachinesSection machines={[]} loading />);
    expect(rendered.container.textContent).toContain("Loading paired machines…");

    rendered.rerender(
      <PairedPenMachinesSection machines={[]} error="Could not load paired machines." />,
    );
    expect(rendered.container.textContent).toContain("Could not load paired machines.");
  });

  it("renders ready, pending (with Retry button), and refused machines", () => {
    const onRetryIdentity = vi.fn();
    using rendered = render(
      <PairedPenMachinesSection
        machines={[readyMachine, pendingMachine, refusedMachine]}
        onRetryIdentity={onRetryIdentity}
      />,
    );

    expect(rendered.container.textContent).toContain("Mac Studio");
    expect(rendered.container.textContent).toContain("Paired");
    expect(rendered.container.textContent).toContain(pendingMachine.nodeId);
    expect(rendered.container.textContent).toContain("Completing setup…");
    expect(rendered.container.textContent).toContain("Old Laptop");
    expect(rendered.container.textContent).toContain("Removed on machine · scan QR to pair again");

    const retryButton = Array.from(rendered.container.querySelectorAll("button")).find((el) =>
      el.textContent?.includes("Retry"),
    );
    expect(retryButton).toBeDefined();
    act(() => retryButton?.click());
    expect(onRetryIdentity).toHaveBeenCalledOnce();
  });

  it("says a machine paired without a relay is reached over Tailscale or the same network", () => {
    const relayless: PenMachine = {
      ...readyMachine,
      nodeId: "node-relayless-44444444444",
      relays: [],
      direct: ["100.101.1.2:47021", "192.168.1.10:47021"],
      label: "Home Mac",
    };
    using rendered = render(<PairedPenMachinesSection machines={[readyMachine, relayless]} />);
    expect(rendered.container.textContent).toContain("Paired · 1 relay");
    expect(rendered.container.textContent).toContain("Paired · Tailscale or same network");
    expect(rendered.container.textContent).not.toContain("0 relays");
  });
});
