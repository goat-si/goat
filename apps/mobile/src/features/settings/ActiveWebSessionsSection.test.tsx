import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { EnvironmentId } from "@goat2/contracts";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { TemporaryWebSessionAlert, TemporaryWebSessionRow } from "../qr-approval/qrApprovalClient";

vi.mock("react-native", () => ({
  ActivityIndicator: () => <span data-testid="spinner">Loading</span>,
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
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

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: ({ name }: { name: string }) => <span data-symbol={name} />,
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));

const mockGt = (source: string, vars?: Record<string, string | number>) => {
  if (!vars) return source;
  return Object.entries(vars).reduce(
    (acc, [k, v]) => acc.replace(new RegExp(`\\{${k}\\}`, "g"), String(v)),
    source,
  );
};

vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => mockGt,
}));

vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({ title, children }: { title: string; children?: ReactNode }) => (
    <section>
      <h2>{title}</h2>
      {children}
    </section>
  ),
}));

vi.mock("../../state/session", () => ({
  environmentSession: {
    transportSessionValueAtom: () => ({}),
  },
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => ({ _tag: "None" }),
}));

vi.mock("../../connection/penHttpTunnel", () => ({
  PEN_HTTP_HOST: "pen.invalid",
  penAwareFetch: vi.fn(),
}));

import { ActiveWebSessionsSection } from "./ActiveWebSessionsSection";

const FAKE_TARGET = new Goat2PenConnectionTarget({
  environmentId: EnvironmentId.make("env-1"),
  label: "Mac Studio",
  connectionId: "pen:node_1",
  nodeId: "node_1",
  noisePub: "A".repeat(43),
  phoneKeyRef: "goat.pen.key.A",
  relays: ["wss://relay.trygoat.ai"],
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("ActiveWebSessionsSection", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
  });

  it("renders active temporary web sessions, handles 1-tap revoke, surfaces pending_revoke, and shows real-time alerts", async () => {
    const nowMs = Date.parse("2026-12-12T00:00:00Z");
    const rows: TemporaryWebSessionRow[] = [
      {
        sessionId: "tws_1",
        origin: "https://app.trygoat.ai",
        browserLabel: "Safari 19 on macOS",
        ipRegion: "Seoul, KR",
        approverPhoneId: "phone_1",
        createdAt: "2026-12-12T00:00:00Z",
        expiresAt: "2026-12-12T02:00:00Z",
        lastActiveAt: "2026-12-12T00:00:00Z",
        connected: true,
      },
      {
        sessionId: "tws_2",
        origin: "https://nightly.app.trygoat.ai",
        browserLabel: "Chrome 131 on Linux",
        ipRegion: "Tokyo, JP",
        approverPhoneId: "phone_1",
        createdAt: "2026-12-12T00:00:00Z",
        expiresAt: "2026-12-12T01:00:00Z",
        lastActiveAt: "2026-12-12T00:00:00Z",
        connected: false,
      },
    ];

    let alertCb: ((alert: TemporaryWebSessionAlert) => void) | null = null;
    const listActiveWebSessions = vi.fn(async () => rows);
    const revokeActiveWebSession = vi
      .fn()
      .mockResolvedValueOnce({
        revoked: true,
        status: "pending_revoke" as const,
        sessionId: "tws_1",
        durableLocalFence: true,
        penAcknowledged: false,
      })
      .mockResolvedValueOnce({
        revoked: true,
        status: "revoked" as const,
        sessionId: "tws_1",
        durableLocalFence: true,
        penAcknowledged: true,
      })
      .mockResolvedValueOnce({
        revoked: true,
        status: "revoked" as const,
        all: true,
        revokedCount: 1,
        durableLocalFence: true,
        penAcknowledged: true,
      });

    await act(async () => {
      root.render(
        <ActiveWebSessionsSection
          environmentId={EnvironmentId.make("env-1")}
          target={FAKE_TARGET}
          depsOverride={{
            nowMs: () => nowMs,
            listActiveWebSessions,
            revokeActiveWebSession,
            subscribeAlerts: (cb) => {
              alertCb = cb;
              return () => {
                alertCb = null;
              };
            },
          }}
        />,
      );
    });
    await flush();

    expect(container.textContent).toContain("https://app.trygoat.ai");
    expect(container.textContent).toContain("Safari 19 on macOS · Seoul, KR");
    expect(container.textContent).toContain("Connected · 2h left");
    expect(container.textContent).toContain("https://nightly.app.trygoat.ai");
    expect(container.textContent).toContain("Idle · 1h left");

    // 1. First revoke hits asymmetric partition -> pending_revoke notice MUST appear and session stays visible until confirmed.
    const revokeOneBtn = container.querySelector(
      'button[aria-label="Revoke session on https://app.trygoat.ai"]',
    ) as HTMLButtonElement;
    await act(async () => {
      revokeOneBtn.click();
    });
    await flush();
    expect(revokeActiveWebSession).toHaveBeenCalledWith(FAKE_TARGET, { sessionId: "tws_1" });
    expect(container.textContent).toContain("Revocation queued: waiting for host acknowledgement");
    expect(container.textContent).toContain("https://app.trygoat.ai");

    // 2. Second revoke succeeds with status: "revoked" -> row removed.
    await act(async () => {
      revokeOneBtn.click();
    });
    await flush();
    expect(container.textContent).toContain("Temporary web session revoked.");
    expect(container.textContent).not.toContain("https://app.trygoat.ai");
    expect(container.textContent).toContain("https://nightly.app.trygoat.ai");

    // 3. Real-time alert triggers immediate alert banner with Revoke now.
    await act(async () => {
      alertCb?.({
        sessionId: "tws_live",
        origin: "https://app.trygoat.ai",
        browserLabel: "Edge on Windows",
        ipRegion: "NYC, US",
        createdAt: "2026-12-12T00:05:00Z",
        expiresAt: "2026-12-12T02:05:00Z",
      });
    });
    await flush();
    expect(container.textContent).toContain("New temporary web session started");
    expect(container.textContent).toContain("Edge on Windows · NYC, US");

    // 4. Revoke all clears remaining sessions and alert banner.
    const revokeAllBtn = container.querySelector(
      'button[aria-label="Revoke all"]',
    ) as HTMLButtonElement;
    await act(async () => {
      revokeAllBtn.click();
    });
    await flush();
    expect(revokeActiveWebSession).toHaveBeenLastCalledWith(FAKE_TARGET, { all: true });
    expect(container.textContent).toContain("All temporary web sessions revoked.");
  });
});
