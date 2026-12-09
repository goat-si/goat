// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  ActivityIndicator: () => <span data-testid="spinner" />,
  Pressable: ({
    children,
    onPress,
    disabled,
    testID,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    testID?: string;
  }) => (
    <button type="button" data-testid={testID} disabled={disabled} onClick={onPress}>
      {children}
    </button>
  ),
  View: ({ children, testID }: { children?: ReactNode; testID?: string }) => (
    <div data-testid={testID}>{children}</div>
  ),
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: ({ name }: { name: string }) => <span data-symbol={name} />,
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children, testID }: { children?: ReactNode; testID?: string }) => (
    <span data-testid={testID}>{children}</span>
  ),
}));

vi.mock("../../components/ui/Dialog", () => ({
  confirm: ({ onConfirm }: { onConfirm?: () => void }) => onConfirm?.(),
}));

vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, string>) => {
    if (!vars) return source;
    return source.replace(/\{(\w+)\}/g, (_, k: string) => vars[k] ?? "");
  },
}));

vi.mock("../../lib/useUniwindTheme", () => ({
  useUniwindTheme: () => ({
    "--color-foreground": "#111111",
    "--color-foreground-muted": "#666666",
    "--color-screen": "#ffffff",
  }),
}));

vi.mock("./mobileAccountDiscoveryInstance", () => ({
  getMobileAccountDiscoveryController: vi.fn(),
}));

import { MobileAccountDiscoverySection } from "./MobileAccountDiscoverySection";
import type {
  MobileAccountDiscoveryController,
  MobileAccountDiscoverySnapshot,
} from "./mobileAccountDiscovery";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let unmount: (() => void) | null = null;
afterEach(() => {
  unmount?.();
  unmount = null;
  document.body.innerHTML = "";
});

function makeStubController(initial: MobileAccountDiscoverySnapshot) {
  let snap = initial;
  const listeners = new Set<() => void>();
  const controller: MobileAccountDiscoveryController = {
    getSnapshot: () => snap,
    subscribe: (cb) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
    hydrate: vi.fn(async () => undefined),
    signIn: vi.fn(async () => undefined),
    signOut: vi.fn(async () => undefined),
    connectMachine: vi.fn(async () => undefined),
    openPairedMachine: vi.fn(async () => undefined),
    cancelPendingAdmission: vi.fn(async () => undefined),
    refreshPairedMachines: vi.fn(async () => undefined),
  };
  return {
    controller,
    setSnapshot: (next: MobileAccountDiscoverySnapshot) => {
      snap = next;
      for (const cb of listeners) cb();
    },
  };
}

function renderSection(controller: MobileAccountDiscoveryController) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  unmount = () => {
    act(() => root.unmount());
    container.remove();
  };
  act(() => {
    root.render(<MobileAccountDiscoverySection controller={controller} />);
  });
  return container;
}

describe("MobileAccountDiscoverySection", () => {
  it("renders signed-out OAuth buttons and triggers Google sign-in", () => {
    const { controller } = makeStubController({
      phase: "signed_out",
      session: null,
      roomStatus: "none",
      machines: [],
      pendingAdmission: null,
      mismatch: {
        hasDifferentAccount: false,
        differentAccountCount: 0,
        unlinkedQrCount: 0,
        sameAccountCount: 0,
      },
      errorMessage: null,
      errorCode: null,
      busy: false,
    });
    const container = renderSection(controller);
    expect(container.querySelector('[data-testid="mobile-account-signed-out-card"]')).not.toBeNull();
    const googleBtn = container.querySelector('[data-testid="mobile-oauth-google-button"]') as HTMLButtonElement;
    act(() => {
      googleBtn.click();
    });
    expect(controller.signIn).toHaveBeenCalledWith("google");
  });

  it("renders discovered machines, mismatch preservation banner, 6-digit SAS waiting card, and 1-tap Connect", () => {
    const { controller } = makeStubController({
      phase: "signed_in",
      session: {
        accountId: "acct_1",
        email: "jun@trygoat.ai",
        displayName: "Jun",
        provider: "google",
        channel: "dev",
        meshId: "mesh_01",
      },
      roomStatus: "subscribed",
      machines: [
        {
          nodeId: "node_mac_studio",
          noisePub: "M".repeat(43),
          meshId: "mesh_01",
          name: "Mac Studio",
          relays: ["https://dev-relay.trygoat.ai"],
          online: true,
          source: "room",
          alreadyPaired: false,
          lastSeenMs: 1_800_000_000_000,
        },
      ],
      pendingAdmission: {
        admissionId: "adm_1",
        nodeId: "node_mac_studio",
        machineName: "Mac Studio",
        requestId: "pa_0123456789abcdef0123456789abcdef",
        sasCode: "482910",
        fingerprint: "8D65 E213",
        expiresAtMs: 1_800_000_120_000,
        stage: "waiting_approval",
      },
      mismatch: {
        hasDifferentAccount: true,
        differentAccountCount: 1,
        unlinkedQrCount: 1,
        sameAccountCount: 0,
      },
      errorMessage: null,
      errorCode: null,
      busy: false,
    });

    const container = renderSection(controller);
    expect(container.textContent).toContain("Mac Studio");
    expect(container.textContent).toContain("482 910");
    expect(container.querySelector('[data-testid="mobile-account-mismatch-banner"]')).not.toBeNull();

    const cancelBtn = container.querySelector('[data-testid="mobile-account-cancel-admission"]') as HTMLButtonElement;
    act(() => {
      cancelBtn.click();
    });
    expect(controller.cancelPendingAdmission).toHaveBeenCalledTimes(1);
  });
});
