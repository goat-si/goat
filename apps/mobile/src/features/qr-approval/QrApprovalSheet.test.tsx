import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { EnvironmentId } from "@goat2/contracts";
import { buildMeshJoinQrUri, buildTempWebQrUri, parseMeshJoinQrUri, parseTempWebQrUri } from "@goat2/shared/qrApproval";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  ActivityIndicator: () => <span data-testid="spinner">Loading</span>,
  Platform: { OS: "ios" },
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  View: ({ children, ...rest }: { children?: ReactNode; [k: string]: unknown }) => (
    <div {...rest}>{children}</div>
  ),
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

vi.mock("expo-haptics", () => ({
  notificationAsync: vi.fn(async () => undefined),
  NotificationFeedbackType: { Success: "success", Error: "error" },
}));

vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span data-testid="spinner">Loading</span>,
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: ({ name }: { name: string }) => <span data-symbol={name} />,
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  AppTextInput: ({
    value,
    onChangeText,
    placeholder,
    accessibilityLabel,
    maxLength,
  }: {
    value?: string;
    onChangeText?: (text: string) => void;
    placeholder?: string;
    accessibilityLabel?: string;
    maxLength?: number;
  }) => (
    <input
      aria-label={accessibilityLabel}
      placeholder={placeholder}
      maxLength={maxLength}
      value={value ?? ""}
      onChange={(e) => onChangeText?.(e.target.value)}
    />
  ),
}));

vi.mock("../../components/ui/ModalSheet", () => ({
  ModalSheet: ({ title, children }: { title: string; children?: ReactNode }) => (
    <div data-testid="modal-sheet">
      <h1>{title}</h1>
      {children}
    </div>
  ),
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

vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({ environments: [] }),
}));

vi.mock("../../connection/penHttpTunnel", () => ({
  PEN_HTTP_HOST: "pen.invalid",
  penAwareFetch: vi.fn(),
}));

import { QrApprovalHttpError } from "./qrApprovalClient";
import { QrApprovalSheet, type QrApprovalFlowDeps } from "./QrApprovalSheet";

const FAKE_TARGET = new Goat2PenConnectionTarget({
  environmentId: EnvironmentId.make("env-approver-1"),
  label: "Mac Studio",
  connectionId: "pen:node_approver_1",
  nodeId: "node_approver_1",
  noisePub: "A".repeat(43),
  phoneKeyRef: "goat.pen.key.A",
  relays: ["wss://relay.trygoat.ai"],
});

const HASH43 = "dtREBKVoRJMK2oTcdzpaEaj5dr7ZDGCulF_NNP1PzsI";

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

function setInputValue(input: HTMLInputElement, next: string) {
  const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, next);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("QrApprovalSheet", () => {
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

  it("renders Scenario 1 mesh-join metadata, requires active 6-digit input, invokes biometric sign + approve, and handles bind-key prompt", async () => {
    const nowMs = 1_765_497_600_000;
    const uri = buildMeshJoinQrUri({
      joinChallenge: "abcdefghijklmnopqrstuv",
      newDevicePubKeyHash: HASH43,
      targetMeshId: "mesh_1",
      approverNodeId: "node_approver_1",
      requestId: "req_1234567890ab",
      nowMs,
      ttlSec: 90,
    });
    const parsed = parseMeshJoinQrUri(uri, nowMs);
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) throw new Error("unreachable");

    const onClose = vi.fn();
    const onApproved = vi.fn();
    const signMeshJoinApproval = vi.fn(async (params) => ({
      signature: "G".repeat(86),
      approverSignPub: "S".repeat(43),
      verifyCode: `${params.verifyCodeDigits.slice(0, 3)} ${params.verifyCodeDigits.slice(3, 6)}`,
      biometricProtection: "ios_keychain_biometry" as const,
    }));
    const approveMeshJoinQr = vi.fn(async () => ({ state: "approved", requestId: "req_1234567890ab" }));
    const signPhoneBindSessionProof = vi.fn(async () => ({
      signPub: "S".repeat(43),
      proof: "P".repeat(86),
      biometricProtection: "ios_keychain_biometry" as const,
    }));
    const requestBindApprovalSignKey = vi.fn(async () => ({
      state: "pending_owner_confirmation" as const,
      bindId: "bind_1",
      phoneId: "phone_owner_1",
      signPub: "S".repeat(43),
      pairingGen: 0,
      expiresAtMs: nowMs + 300_000,
    }));

    const deps: Partial<QrApprovalFlowDeps> = {
      nowMs: () => nowMs,
      resolvePhoneApprovalContext: vi.fn(async () => ({
        accountId: "acct_1",
        meshId: "mesh_1",
        phoneId: "phone_owner_1",
        noisePub: "A".repeat(43),
      })),
      inspectMeshJoinQr: vi.fn(async () => ({
        requestId: "req_1234567890ab",
        meshId: "mesh_1",
        accountId: "acct_1",
        approverNodeId: "node_approver_1",
        deviceName: "New MacBook Pro",
        os: "macOS 15",
        observedIp: "203.0.113.42",
        region: "Seoul, KR",
        email: "jun@trygoat.ai",
        hostFingerprint: "8D65 E213 933E 02A1",
        devicePubKeyHash: HASH43,
        newDeviceSignPub: "B".repeat(43),
        newDeviceNoisePub: "C".repeat(43),
        qrExpiresAtMs: nowMs + 90_000,
      })),
      signMeshJoinApproval,
      approveMeshJoinQr,
      signPhoneBindSessionProof,
      requestBindApprovalSignKey,
    };

    await act(async () => {
      root.render(
        <QrApprovalSheet
          request={{ kind: "mesh_join", payload: parsed.payload }}
          onClose={onClose}
          onApproved={onApproved}
          targetsOverride={[
            {
              environmentId: "env-approver-1",
              label: "Mac Studio",
              connected: true,
              target: FAKE_TARGET,
            },
          ]}
          depsOverride={deps}
        />,
      );
    });
    await flush();

    const text = container.textContent ?? "";
    expect(text).toContain("New MacBook Pro");
    expect(text).toContain("macOS 15");
    expect(text).toContain("203.0.113.42 · Seoul, KR");
    expect(text).toContain("jun@trygoat.ai");
    expect(text).toContain("8D65 E213 933E 02A1");
    expect(text).toContain("Only approve if you just scanned this QR on your own computer right in front of you.");

    const declineBtn = container.querySelector('button[aria-label="Decline"]') as HTMLButtonElement;
    const approveBtn = container.querySelector(
      'button[aria-label="Approve with Biometrics"]',
    ) as HTMLButtonElement;
    expect(declineBtn).not.toBeNull();
    expect(approveBtn).not.toBeNull();
    // Active input required (never auto-filled).
    const input = container.querySelector('input[aria-label="6-digit verification code"]') as HTMLInputElement;
    expect(input.value).toBe("");
    expect(approveBtn.disabled).toBe(true);

    // Clicking Decline exits cleanly without approving.
    await act(async () => {
      declineBtn.click();
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(approveMeshJoinQr).not.toHaveBeenCalled();

    // Enter 6 digits -> Approve button enables.
    await act(async () => {
      setInputValue(input, "482917");
    });
    expect(approveBtn.disabled).toBe(false);

    // Simulate first call needing key binding.
    approveMeshJoinQr.mockRejectedValueOnce(
      new QrApprovalHttpError(403, "approval_sign_key_required", "Confirm key binding first"),
    );
    await act(async () => {
      approveBtn.click();
    });
    await flush();
    expect(container.textContent).toContain("Bind phone approval key");

    const bindBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Request approval key binding"),
    );
    expect(bindBtn).toBeDefined();
    await act(async () => {
      bindBtn!.click();
    });
    await flush();
    expect(signPhoneBindSessionProof).toHaveBeenCalledTimes(1);
    expect(requestBindApprovalSignKey).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("Confirm the key binding request on Mac Studio");

    // Retry approval after Desktop confirms -> succeeds.
    await act(async () => {
      approveBtn.click();
    });
    await flush();
    expect(signMeshJoinApproval).toHaveBeenCalledWith(
      expect.objectContaining({
        verifyCodeDigits: "482917",
        approverPhoneId: "phone_owner_1",
      }),
    );
    expect(approveMeshJoinQr).toHaveBeenLastCalledWith(
      FAKE_TARGET,
      expect.objectContaining({
        requestId: "req_1234567890ab",
        verifyCode: "482 917",
        signature: "G".repeat(86),
      }),
    );
    expect(onApproved).toHaveBeenCalledWith({ kind: "mesh_join" });
  });

  it("renders Scenario 2 origin, read-only disclosure, anti-Quishing warning, and requires 2-digit number match", async () => {
    const nowMs = 1_765_497_600_000;
    const uri = buildTempWebQrUri({
      qrSessionId: "sess_1234567890",
      nonce: "abcdefghijklmnopqrstuv",
      webPubKeyHash: HASH43,
      origin: "https://app.trygoat.ai",
      nowMs,
      ttlSec: 60,
    });
    const parsed = parseTempWebQrUri(uri, nowMs);
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) throw new Error("unreachable");

    const onApproved = vi.fn();
    const approveTempWebQr = vi.fn(async () => ({
      ok: true,
      grantId: "grant_1234567890123456",
      sessionId: "sess_1234567890",
    }));

    const deps: Partial<QrApprovalFlowDeps> = {
      nowMs: () => nowMs,
      generateGrantId: () => "grant_1234567890123456",
      resolvePhoneApprovalContext: vi.fn(async () => ({
        accountId: "acct_1",
        meshId: "mesh_1",
        phoneId: "phone_owner_1",
        noisePub: "A".repeat(43),
      })),
      inspectTempWebQr: vi.fn(async () => ({
        qrSessionId: "sess_1234567890",
        origin: "https://app.trygoat.ai",
        browserLabel: "Safari 19 on macOS",
        ipRegion: "Seoul, KR",
        webSignPub: "W".repeat(43),
        webNoisePub: "N".repeat(43),
        webPubKeyHash: HASH43,
        expiresAtMs: nowMs + 60_000,
      })),
      signTempWebGrantApproval: vi.fn(async (params) => ({
        grant: {
          v: 1 as const,
          grantId: params.grantId,
          accountId: params.accountId,
          meshId: params.meshId,
          targetNodeId: params.targetNodeId,
          sessionId: params.sessionId,
          nonce: params.nonce,
          origin: params.origin,
          webSignPub: params.webSignPub,
          webNoisePub: params.webNoisePub,
          scope: "temporary_web_session" as const,
          issuedAtMs: params.issuedAtMs,
          expiresAtMs: params.expiresAtMs,
          idleTimeoutMs: params.idleTimeoutMs,
          approverPhoneId: params.approverPhoneId,
          approverSignPub: "S".repeat(43),
          sig: "G".repeat(86),
        },
        biometricProtection: "ios_keychain_biometry" as const,
      })),
      approveTempWebQr,
    };

    await act(async () => {
      root.render(
        <QrApprovalSheet
          request={{ kind: "temp_web", payload: parsed.payload }}
          onClose={vi.fn()}
          onApproved={onApproved}
          targetsOverride={[
            {
              environmentId: "env-approver-1",
              label: "Mac Studio",
              connected: true,
              target: FAKE_TARGET,
            },
          ]}
          depsOverride={deps}
        />,
      );
    });
    await flush();

    const text = container.textContent ?? "";
    expect(text).toContain("https://app.trygoat.ai");
    expect(text).toContain("Read-only temporary access · 2 hours max");
    expect(text).toContain("Safari 19 on macOS");
    expect(text).toContain("Seoul, KR");
    expect(text).toContain("Never approve a code someone sent you by chat, email, or screenshot.");

    const input = container.querySelector('input[aria-label="2-digit number match"]') as HTMLInputElement;
    const approveBtn = container.querySelector(
      'button[aria-label="Approve Temporary Web Access"]',
    ) as HTMLButtonElement;
    expect(input.value).toBe("");
    expect(approveBtn.disabled).toBe(true);

    await act(async () => {
      setInputValue(input, "42");
    });
    expect(approveBtn.disabled).toBe(false);

    await act(async () => {
      approveBtn.click();
    });
    await flush();

    expect(approveTempWebQr).toHaveBeenCalledWith(
      expect.any(String),
      expect.objectContaining({
        qrSessionId: "sess_1234567890",
        numberMatch: "42",
        grant: expect.objectContaining({
          scope: "temporary_web_session",
          origin: "https://app.trygoat.ai",
          targetNodeId: "node_approver_1",
        }),
      }),
    );
    expect(onApproved).toHaveBeenCalledWith({ kind: "temp_web" });
  });
});
