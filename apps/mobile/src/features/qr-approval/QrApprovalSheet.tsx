// Biometric-gated QR approval modal for Scenario 1 (Permanent Mesh Join) and
// Scenario 2 (Ephemeral Temporary Web Login).
// Enforces C4 T1-T4 invariants + $dev-design (neutral controls, equally prominent Decline/Approve,
// tabular-nums codes & countdowns, zero auto-fill of verification digits).
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import type { MeshJoinQrPayload, TempWebQrPayload } from "@goat2/shared/qrApproval";
import * as Haptics from "expo-haptics";
import { useCallback, useEffect, useMemo, useState } from "react";
import { Pressable, ScrollView, View } from "react-native";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput } from "../../components/ui/AppText";
import { ModalSheet } from "../../components/ui/ModalSheet";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { useAppActive } from "../../lib/appState";
import { cn } from "../../lib/cn";
import { useEnvironments } from "../../state/environments";
import { DEFAULT_MOBILE_LOGIN_URL } from "../cloud/mobileOAuth";
import { isGoat2PenTarget } from "../settings/SettingsRouteScreen.logic";
import {
  normalizeMeshVerifyCode,
  signMeshJoinApproval,
  signPhoneBindSessionProof,
  signTempWebGrantApproval,
} from "./biometricGate";
import {
  approveMeshJoinQr,
  approveTempWebQr,
  inspectMeshJoinQr,
  inspectTempWebQr,
  QrApprovalHttpError,
  requestBindApprovalSignKey,
  type MeshJoinInspectResponse,
  type TempWebInspectResponse,
} from "./qrApprovalClient";
import {
  generateGrantIdBase64Url,
  resolvePhoneApprovalContext,
  type QrApprovalHostOption,
} from "./qrApprovalContext";

const TEMP_WEB_DEFAULT_TTL_MS = 2 * 60 * 60 * 1000;
const TEMP_WEB_DEFAULT_IDLE_MS = 30 * 60 * 1000;

export type QrApprovalRequest =
  | { readonly kind: "mesh_join"; readonly payload: MeshJoinQrPayload }
  | { readonly kind: "temp_web"; readonly payload: TempWebQrPayload };

export interface QrApprovalFlowDeps {
  readonly inspectMeshJoinQr: typeof inspectMeshJoinQr;
  readonly approveMeshJoinQr: typeof approveMeshJoinQr;
  readonly inspectTempWebQr: typeof inspectTempWebQr;
  readonly approveTempWebQr: typeof approveTempWebQr;
  readonly requestBindApprovalSignKey: typeof requestBindApprovalSignKey;
  readonly signMeshJoinApproval: typeof signMeshJoinApproval;
  readonly signTempWebGrantApproval: typeof signTempWebGrantApproval;
  readonly signPhoneBindSessionProof: typeof signPhoneBindSessionProof;
  readonly resolvePhoneApprovalContext: typeof resolvePhoneApprovalContext;
  readonly generateGrantId: () => Promise<string> | string;
  readonly nowMs: () => number;
}

const DEFAULT_DEPS: QrApprovalFlowDeps = {
  inspectMeshJoinQr,
  approveMeshJoinQr,
  inspectTempWebQr,
  approveTempWebQr,
  requestBindApprovalSignKey,
  signMeshJoinApproval,
  signTempWebGrantApproval,
  signPhoneBindSessionProof,
  resolvePhoneApprovalContext,
  generateGrantId: generateGrantIdBase64Url,
  nowMs: () => Date.now(),
};

export interface QrApprovalSheetProps {
  readonly request: QrApprovalRequest;
  readonly onClose: () => void;
  readonly onApproved?: (summary: { readonly kind: "mesh_join" | "temp_web" }) => void;
  readonly loginBaseUrl?: string;
  readonly allowLoopbackOriginForTests?: boolean;
  readonly targetsOverride?: ReadonlyArray<QrApprovalHostOption>;
  readonly depsOverride?: Partial<QrApprovalFlowDeps>;
}

function MetadataRow(props: {
  readonly label: string;
  readonly value: string;
  readonly mono?: boolean;
}) {
  return (
    <View className="flex-row items-start justify-between gap-3 py-1.5">
      <Text className="text-xs text-foreground-muted">{props.label}</Text>
      <Text
        selectable
        className={cn(
          "flex-1 text-right text-xs text-foreground",
          props.mono ? "font-mono" : "font-goat-medium",
        )}
        style={props.mono ? { fontVariant: ["tabular-nums"] } : undefined}
      >
        {props.value}
      </Text>
    </View>
  );
}

function formatApprovalError(err: unknown, gt: SafeGTFn): string {
  if (err instanceof QrApprovalHttpError) {
    switch (err.code) {
      case "qr_challenge_expired":
      case "challenge_expired":
        return gt("This QR code expired. Show a fresh QR code and scan again.");
      case "qr_challenge_burned":
      case "challenge_burned":
        return gt("This QR code was canceled after an incorrect code. Show a new QR code and try again.");
      case "rate_limited":
        return gt("Too many QR approval attempts. Wait a few minutes and try again.");
      case "invalid_verify_code":
        return gt("The 6-digit code did not match. Show a new QR code and try again.");
      case "conflict_non_solo":
        return gt("That computer already belongs to another mesh or has paired devices.");
      case "origin_not_allowed":
        return gt("This website origin is not allowed for temporary web login.");
      case "pubkey_hash_mismatch":
        return gt("The device keys from the server did not match the scanned QR code.");
      case "approval_sign_key_required":
        return gt("Confirm this phone's biometric approval key on your computer first.");
      default:
        return err.message;
    }
  }
  if (err && typeof err === "object" && "code" in err) {
    const code = (err as { readonly code?: unknown }).code;
    if (code === "ERR_BIOMETRIC_CANCELLED") {
      return gt("Biometric confirmation was canceled.");
    }
    if (code === "ERR_BIOMETRIC_UNAVAILABLE") {
      return gt("Face ID or device biometrics must be enabled to approve.");
    }
  }
  return err instanceof Error ? err.message : gt("Could not complete approval.");
}

async function requestBindApprovalSignKeyWithRetry(params: {
  readonly deps: QrApprovalFlowDeps;
  readonly target: Goat2PenConnectionTarget;
  readonly meshId: string;
  readonly phoneId: string;
  readonly noisePub: string;
  readonly reason: string;
}): Promise<{ readonly alreadyBoundSameKey: boolean }> {
  let pairingGen = 0;
  for (let attempt = 0; attempt < 2; attempt += 1) {
    const proof = await params.deps.signPhoneBindSessionProof({
      meshId: params.meshId,
      phoneId: params.phoneId,
      pairingGen,
      noisePubBase64Url: params.noisePub,
      reason: params.reason,
    });
    try {
      const res = await params.deps.requestBindApprovalSignKey(params.target, {
        meshId: params.meshId,
        pairingGen,
        signPub: proof.signPub,
        proof: proof.proof,
      });
      return { alreadyBoundSameKey: res.state === "already_bound_same_key" };
    } catch (err) {
      if (
        attempt === 0 &&
        err instanceof QrApprovalHttpError &&
        err.code === "pairing_gen_mismatch" &&
        err.pairingGen !== undefined
      ) {
        pairingGen = err.pairingGen;
        continue;
      }
      throw err;
    }
  }
  return { alreadyBoundSameKey: false };
}

function isApprovalSignKeyRequiredError(err: unknown): boolean {
  return err instanceof QrApprovalHttpError && err.code === "approval_sign_key_required";
}

type SubmittedApproval =
  | {
      readonly kind: "mesh_join";
      readonly target: Goat2PenConnectionTarget;
      readonly meshInspect: MeshJoinInspectResponse;
      readonly joinChallenge: string;
      readonly verifyCodeInput: string;
      readonly reason: string;
    }
  | {
      readonly kind: "temp_web";
      readonly target: Goat2PenConnectionTarget;
      readonly webInspect: TempWebInspectResponse;
      readonly loginBaseUrl: string;
      readonly nonce: string;
      readonly digits: string;
      readonly reason: string;
    };

async function submitApprovalFlow(
  deps: QrApprovalFlowDeps,
  payload: SubmittedApproval,
): Promise<"mesh_join" | "temp_web"> {
  if (payload.kind === "mesh_join") {
    const ctx = await deps.resolvePhoneApprovalContext(payload.target, {
      accountId: payload.meshInspect.accountId,
      meshId: payload.meshInspect.meshId,
    });
    const approvedAtMs = deps.nowMs();
    const signed = await deps.signMeshJoinApproval({
      meshId: payload.meshInspect.meshId,
      accountId: payload.meshInspect.accountId,
      approverNodeId: payload.meshInspect.approverNodeId,
      requestId: payload.meshInspect.requestId,
      joinChallenge: payload.joinChallenge,
      qrExpiresAtMs: payload.meshInspect.qrExpiresAtMs,
      newDeviceSignPub: payload.meshInspect.newDeviceSignPub,
      newDeviceNoisePub: payload.meshInspect.newDeviceNoisePub,
      hostFingerprint: payload.meshInspect.hostFingerprint,
      verifyCodeDigits: payload.verifyCodeInput,
      approverPhoneId: ctx.phoneId,
      approvedAtMs,
      reason: payload.reason,
    });
    await deps.approveMeshJoinQr(payload.target, {
      requestId: payload.meshInspect.requestId,
      challenge: payload.joinChallenge,
      verifyCode: signed.verifyCode,
      devicePubKeyHash: payload.meshInspect.devicePubKeyHash,
      signature: signed.signature,
      approvedAtMs,
    });
    return "mesh_join";
  }

  const ctx = await deps.resolvePhoneApprovalContext(payload.target);
  const issuedAtMs = deps.nowMs();
  const grantId = await deps.generateGrantId();
  const signed = await deps.signTempWebGrantApproval({
    accountId: ctx.accountId,
    meshId: ctx.meshId,
    targetNodeId: payload.target.nodeId,
    grantId,
    sessionId: payload.webInspect.qrSessionId,
    nonce: payload.nonce,
    origin: payload.webInspect.origin,
    webSignPub: payload.webInspect.webSignPub,
    webNoisePub: payload.webInspect.webNoisePub,
    issuedAtMs,
    expiresAtMs: issuedAtMs + TEMP_WEB_DEFAULT_TTL_MS,
    idleTimeoutMs: TEMP_WEB_DEFAULT_IDLE_MS,
    approverPhoneId: ctx.phoneId,
    ...(payload.webInspect.browserLabel ? { browserLabel: payload.webInspect.browserLabel } : {}),
    ...(payload.webInspect.ipRegion ? { ipRegion: payload.webInspect.ipRegion } : {}),
    reason: payload.reason,
  });
  await deps.approveTempWebQr(payload.loginBaseUrl, {
    qrSessionId: payload.webInspect.qrSessionId,
    nonce: payload.nonce,
    numberMatch: payload.digits,
    grant: signed.grant,
  });
  return "temp_web";
}

export function QrApprovalSheet(props: QrApprovalSheetProps) {
  const gt = useSafeGT();
  const { environments } = useEnvironments();
  const deps = useMemo<QrApprovalFlowDeps>(
    () => ({ ...DEFAULT_DEPS, ...(props.depsOverride ?? {}) }),
    [props.depsOverride],
  );
  const loginBaseUrl = props.loginBaseUrl ?? DEFAULT_MOBILE_LOGIN_URL;

  const hostOptions = useMemo<ReadonlyArray<QrApprovalHostOption>>(() => {
    if (props.targetsOverride) return props.targetsOverride;
    return environments.filter(isGoat2PenTarget).map((env) => ({
      environmentId: env.environmentId,
      label: env.label,
      connected: env.connection.phase === "connected",
      target: env.entry.target as Goat2PenConnectionTarget,
    }));
  }, [environments, props.targetsOverride]);

  const initialTarget = useMemo(() => {
    if (props.request.kind === "mesh_join") {
      const nodeId = props.request.payload.approverNodeId;
      const exact = hostOptions.find((opt) => opt.target.nodeId === nodeId);
      if (exact) return exact;
    }
    return hostOptions.find((opt) => opt.connected) ?? hostOptions[0] ?? null;
  }, [hostOptions, props.request]);

  const [selectedEnvironmentId, setSelectedEnvironmentId] = useState<string | null>(
    initialTarget?.environmentId ?? null,
  );
  const selectedHost =
    hostOptions.find((opt) => opt.environmentId === selectedEnvironmentId) ?? initialTarget;

  const [loading, setLoading] = useState(true);
  const [submitting, setSubmitting] = useState(false);
  const [bindingKey, setBindingKey] = useState(false);
  const [bindPendingOnDesktop, setBindPendingOnDesktop] = useState(false);
  const [needsSignKeyBind, setNeedsSignKeyBind] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [approved, setApproved] = useState(false);

  const [meshInspect, setMeshInspect] = useState<MeshJoinInspectResponse | null>(null);
  const [webInspect, setWebInspect] = useState<TempWebInspectResponse | null>(null);
  const [verifyCodeInput, setVerifyCodeInput] = useState("");
  const [numberMatchInput, setNumberMatchInput] = useState("");
  const [nowMs, setNowMs] = useState(() => deps.nowMs());

  const expiresAtMs =
    props.request.kind === "mesh_join"
      ? (meshInspect?.qrExpiresAtMs ?? props.request.payload.expSec * 1000)
      : (webInspect?.expiresAtMs ?? props.request.payload.expSec * 1000);
  const remainingSec = Math.max(0, Math.ceil((expiresAtMs - nowMs) / 1000));
  const isExpired = remainingSec <= 0;
  const appActive = useAppActive();

  useEffect(() => {
    if (!appActive || isExpired || approved) return;
    setNowMs(deps.nowMs());
    const timer = setInterval(() => setNowMs(deps.nowMs()), 1000);
    return () => clearInterval(timer);
  }, [appActive, isExpired, approved, deps]);

  const loadInspect = useCallback(async () => {
    setLoading(true);
    setError(null);
    if (props.request.kind === "mesh_join") {
      if (!selectedHost) {
        setError(
          gt("Pair this phone with the approving GOAT 2 computer before approving a new device."),
        );
        setLoading(false);
        return;
      }
      try {
        const ctx = await deps.resolvePhoneApprovalContext(selectedHost.target, {
          meshId: props.request.payload.targetMeshId,
        });
        const inspected = await deps.inspectMeshJoinQr(selectedHost.target, {
          payload: props.request.payload,
          accountId: ctx.accountId,
        });
        setMeshInspect(inspected);
      } catch (err) {
        setError(formatApprovalError(err, gt));
      }
      setLoading(false);
      return;
    }

    try {
      const inspected = await deps.inspectTempWebQr(loginBaseUrl, props.request.payload, {
        allowLoopbackOriginForTests: props.allowLoopbackOriginForTests,
      });
      setWebInspect(inspected);
    } catch (err) {
      setError(formatApprovalError(err, gt));
    }
    setLoading(false);
  }, [deps, gt, loginBaseUrl, props.allowLoopbackOriginForTests, props.request, selectedHost]);

  useEffect(() => {
    void loadInspect();
  }, [loadInspect]);

  const handleRequestSignKeyBind = async () => {
    if (!selectedHost || bindingKey) return;
    const hints =
      props.request.kind === "mesh_join"
        ? {
            accountId: meshInspect?.accountId,
            meshId: meshInspect?.meshId ?? props.request.payload.targetMeshId,
          }
        : undefined;
    setBindingKey(true);
    setError(null);
    try {
      const ctx = await deps.resolvePhoneApprovalContext(selectedHost.target, hints);
      const result = await requestBindApprovalSignKeyWithRetry({
        deps,
        target: selectedHost.target,
        meshId: ctx.meshId,
        phoneId: ctx.phoneId,
        noisePub: ctx.noisePub,
        reason: gt("Confirm your biometric approval key for GOAT 2"),
      });
      if (result.alreadyBoundSameKey) {
        setNeedsSignKeyBind(false);
        setBindPendingOnDesktop(false);
      } else {
        setBindPendingOnDesktop(true);
      }
    } catch (err) {
      setError(formatApprovalError(err, gt));
    }
    setBindingKey(false);
  };

  const handleApprove = async () => {
    if (submitting || loading || isExpired) return;
    if (!selectedHost) {
      setError(gt("Connect a paired GOAT 2 computer first."));
      return;
    }

    let prepared: SubmittedApproval;
    if (props.request.kind === "mesh_join") {
      if (!meshInspect) {
        setError(gt("QR details have not loaded yet."));
        return;
      }
      const normalizedCode = normalizeMeshVerifyCode(verifyCodeInput);
      if (!normalizedCode) {
        setError(gt("Enter all 6 verification digits shown on the new computer."));
        return;
      }
      prepared = {
        kind: "mesh_join",
        target: selectedHost.target,
        meshInspect,
        joinChallenge: props.request.payload.joinChallenge,
        verifyCodeInput,
        reason: gt("Approve new computer joining your GOAT 2 mesh"),
      };
    } else {
      if (!webInspect) {
        setError(gt("Web login QR details have not loaded yet."));
        return;
      }
      const digits = numberMatchInput.replace(/\D+/g, "");
      if (digits.length !== 2) {
        setError(gt("Enter the 2-digit number shown on the browser."));
        return;
      }
      prepared = {
        kind: "temp_web",
        target: selectedHost.target,
        webInspect,
        loginBaseUrl,
        nonce: props.request.payload.nonce,
        digits,
        reason: gt("Approve read-only temporary web session on GOAT 2"),
      };
    }

    setSubmitting(true);
    setError(null);
    let completedKind: "mesh_join" | "temp_web" | null = null;
    try {
      completedKind = await submitApprovalFlow(deps, prepared);
    } catch (err) {
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
      const needsKey = isApprovalSignKeyRequiredError(err);
      if (needsKey) {
        setNeedsSignKeyBind(true);
      }
      setError(formatApprovalError(err, gt));
    }
    if (completedKind !== null) {
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
      setApproved(true);
      props.onApproved?.({ kind: completedKind });
    }
    setSubmitting(false);
  };

  const title =
    props.request.kind === "mesh_join"
      ? gt("Approve new computer")
      : gt("Approve temporary web login");

  const approveDisabled =
    loading ||
    submitting ||
    isExpired ||
    !selectedHost ||
    (props.request.kind === "mesh_join"
      ? !meshInspect || normalizeMeshVerifyCode(verifyCodeInput) === null
      : !webInspect || numberMatchInput.replace(/\D+/g, "").length !== 2);

  return (
    <ModalSheet title={title} onClose={props.onClose} testID="qr-approval-sheet">
      <ScrollView
        keyboardShouldPersistTaps="handled"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-4 px-4 pb-8 pt-2"
      >
        {approved ? (
          <View className="gap-4 rounded-2xl border border-border bg-card p-5">
            <View className="flex-row items-center gap-2.5">
              <SymbolView
                name="checkmark.circle"
                size={22}
                tintColorClassName="accent-foreground"
                type="monochrome"
              />
              <Text className="font-goat-semibold text-base text-foreground">
                {props.request.kind === "mesh_join"
                  ? gt("Computer approved")
                  : gt("Temporary web login approved")}
              </Text>
            </View>
            <Text className="text-sm text-foreground-muted">
              {props.request.kind === "mesh_join"
                ? gt("The new computer can now join your GOAT 2 mesh. You can revoke its access anytime in Settings > Account.")
                : gt("Read-only temporary access is active for up to 2 hours. You can revoke it anytime in Settings > Account.")}
            </Text>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={gt("Done")}
              onPress={props.onClose}
              className="min-h-12 items-center justify-center rounded-xl bg-foreground px-4 py-3 active:opacity-80"
            >
              <Text className="font-goat-semibold text-sm text-screen">{gt("Done")}</Text>
            </Pressable>
          </View>
        ) : (
          <>
            {/* Anti-Quishing physical-presence warning */}
            <View className="gap-1.5 rounded-2xl border border-danger-border bg-card p-4">
              <View className="flex-row items-center gap-2">
                <SymbolView
                  name="exclamationmark.shield"
                  size={18}
                  tintColorClassName="accent-danger-foreground"
                  type="monochrome"
                />
                <Text className="font-goat-semibold text-sm text-danger-foreground">
                  {gt("Check before approving")}
                </Text>
              </View>
              <Text className="text-xs leading-relaxed text-foreground">
                {props.request.kind === "mesh_join"
                  ? gt("Only approve if you just scanned this QR on your own computer right in front of you.")
                  : gt("Never approve a code someone sent you by chat, email, or screenshot.")}
              </Text>
            </View>

            {loading ? (
              <View className="flex-row items-center gap-3 rounded-2xl border border-border bg-card p-4">
                <AppActivityIndicator />
                <Text className="text-sm text-foreground-muted">
                  {gt("Verifying QR request details…")}
                </Text>
              </View>
            ) : null}

            {/* Verified request metadata */}
            {!loading && props.request.kind === "mesh_join" && meshInspect ? (
              <View className="gap-1 rounded-2xl border border-border bg-card p-4">
                <Text className="mb-1 font-goat-semibold text-sm text-foreground">
                  {gt("New computer details")}
                </Text>
                <MetadataRow label={gt("Device")} value={meshInspect.deviceName} />
                {meshInspect.os ? <MetadataRow label={gt("OS")} value={meshInspect.os} /> : null}
                {meshInspect.observedIp || meshInspect.region ? (
                  <MetadataRow
                    label={gt("Network")}
                    value={[meshInspect.observedIp, meshInspect.region].filter(Boolean).join(" · ")}
                    mono
                  />
                ) : null}
                {meshInspect.email ? <MetadataRow label={gt("Account")} value={meshInspect.email} /> : null}
                <MetadataRow label={gt("Fingerprint")} value={meshInspect.hostFingerprint} mono />
                <MetadataRow
                  label={gt("Expires")}
                  value={isExpired ? gt("Expired") : gt("{seconds}s", { seconds: remainingSec })}
                  mono
                />
              </View>
            ) : null}

            {!loading && props.request.kind === "temp_web" && webInspect ? (
              <View className="gap-3 rounded-2xl border border-border bg-card p-4">
                <View className="gap-1.5">
                  <Text className="text-xs text-foreground-muted">{gt("Verified website origin")}</Text>
                  <View className="rounded-xl border border-border bg-subtle px-3 py-2.5">
                    <Text selectable className="font-mono text-sm font-goat-semibold text-foreground">
                      {webInspect.origin}
                    </Text>
                  </View>
                </View>

                <View className="rounded-xl border border-border bg-subtle px-3 py-2">
                  <Text className="text-xs font-goat-medium text-foreground">
                    {gt("Read-only temporary access · 2 hours max")}
                  </Text>
                </View>

                <View className="gap-0.5">
                  {webInspect.browserLabel ? (
                    <MetadataRow label={gt("Browser")} value={webInspect.browserLabel} />
                  ) : null}
                  {webInspect.ipRegion ? (
                    <MetadataRow label={gt("Network")} value={webInspect.ipRegion} mono />
                  ) : null}
                  {selectedHost ? (
                    <MetadataRow label={gt("Computer")} value={selectedHost.label} />
                  ) : null}
                  <MetadataRow
                    label={gt("Expires")}
                    value={isExpired ? gt("Expired") : gt("{seconds}s", { seconds: remainingSec })}
                    mono
                  />
                </View>

                {hostOptions.length > 1 ? (
                  <View className="gap-1.5 border-t border-border pt-2.5">
                    <Text className="text-xs text-foreground-muted">
                      {gt("Grant access to computer")}
                    </Text>
                    <View className="flex-row flex-wrap gap-2">
                      {hostOptions.map((opt) => {
                        const active = opt.environmentId === selectedHost?.environmentId;
                        return (
                          <Pressable
                            key={opt.environmentId}
                            accessibilityRole="radio"
                            accessibilityState={{ checked: active }}
                            onPress={() => setSelectedEnvironmentId(opt.environmentId)}
                            className={cn(
                              "rounded-full border px-3 py-1.5",
                              active ? "border-foreground bg-foreground" : "border-border bg-subtle",
                            )}
                          >
                            <Text
                              className={cn(
                                "text-xs font-goat-medium",
                                active ? "text-screen" : "text-foreground",
                              )}
                            >
                              {opt.label}
                            </Text>
                          </Pressable>
                        );
                      })}
                    </View>
                  </View>
                ) : null}
              </View>
            ) : null}

            {/* Active verification input (NEVER auto-filled) */}
            {!loading && ((props.request.kind === "mesh_join" && meshInspect) || (props.request.kind === "temp_web" && webInspect)) ? (
              <View className="gap-2 rounded-2xl border border-border bg-card p-4">
                <Text className="font-goat-semibold text-sm text-foreground">
                  {props.request.kind === "mesh_join"
                    ? gt("Enter 6-digit code from the new computer")
                    : gt("Enter 2-digit number shown in the browser")}
                </Text>
                {props.request.kind === "mesh_join" ? (
                  <AppTextInput
                    value={verifyCodeInput}
                    onChangeText={setVerifyCodeInput}
                    keyboardType="number-pad"
                    maxLength={7}
                    placeholder="000 000"
                    autoCapitalize="none"
                    autoCorrect={false}
                    accessibilityLabel={gt("6-digit verification code")}
                    className="rounded-xl border border-border bg-subtle px-4 py-3 text-center font-mono text-xl font-goat-semibold text-foreground"
                    style={{ fontVariant: ["tabular-nums"] }}
                  />
                ) : (
                  <AppTextInput
                    value={numberMatchInput}
                    onChangeText={setNumberMatchInput}
                    keyboardType="number-pad"
                    maxLength={2}
                    placeholder="00"
                    autoCapitalize="none"
                    autoCorrect={false}
                    accessibilityLabel={gt("2-digit number match")}
                    className="rounded-xl border border-border bg-subtle px-4 py-3 text-center font-mono text-2xl font-goat-semibold text-foreground"
                    style={{ fontVariant: ["tabular-nums"] }}
                  />
                )}
                <Text className="text-xs text-foreground-muted">
                  {gt("One wrong code cancels this QR challenge immediately.")}
                </Text>
              </View>
            ) : null}

            {/* One-time biometric approval key binding guide when host requires key pin */}
            {needsSignKeyBind && selectedHost ? (
              <View className="gap-3 rounded-2xl border border-border bg-card p-4">
                <Text className="font-goat-semibold text-sm text-foreground">
                  {gt("Bind phone approval key")}
                </Text>
                <Text className="text-xs leading-relaxed text-foreground-muted">
                  {bindPendingOnDesktop
                    ? gt("Confirm the key binding request on {machine}, then tap Retry approval below.", {
                        machine: selectedHost.label,
                      })
                    : gt("Before this phone can sign approvals, register its biometric approval key on {machine} and confirm once on Desktop.", {
                        machine: selectedHost.label,
                      })}
                </Text>
                <View className="flex-row gap-2">
                  <Pressable
                    accessibilityRole="button"
                    disabled={bindingKey}
                    onPress={() => void handleRequestSignKeyBind()}
                    className="min-h-11 flex-1 items-center justify-center rounded-xl border border-border bg-subtle-strong px-3 py-2.5 active:opacity-75"
                  >
                    <Text className="font-goat-medium text-xs text-foreground">
                      {bindingKey ? gt("Requesting…") : gt("Request approval key binding")}
                    </Text>
                  </Pressable>
                  {bindPendingOnDesktop ? (
                    <Pressable
                      accessibilityRole="button"
                      disabled={submitting}
                      onPress={() => void handleApprove()}
                      className="min-h-11 items-center justify-center rounded-xl bg-foreground px-4 py-2.5 active:opacity-80"
                    >
                      <Text className="font-goat-semibold text-xs text-screen">
                        {gt("Retry approval")}
                      </Text>
                    </Pressable>
                  ) : null}
                </View>
              </View>
            ) : null}

            {error ? (
              <View className="rounded-2xl border border-danger-border bg-card p-4">
                <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
                  {error}
                </Text>
              </View>
            ) : null}

            {/* Equally prominent Decline and Approve controls */}
            <View className="flex-row gap-3 pt-1">
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("Decline")}
                disabled={submitting}
                onPress={props.onClose}
                className="min-h-12 flex-1 items-center justify-center rounded-xl border border-border bg-subtle-strong px-4 py-3 active:opacity-75"
              >
                <Text className="font-goat-semibold text-sm text-foreground">{gt("Decline")}</Text>
              </Pressable>
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={
                  props.request.kind === "mesh_join"
                    ? gt("Approve with Biometrics")
                    : gt("Approve Temporary Web Access")
                }
                disabled={approveDisabled}
                onPress={() => void handleApprove()}
                className={cn(
                  "min-h-12 flex-1 items-center justify-center rounded-xl bg-foreground px-4 py-3 active:opacity-80",
                  approveDisabled ? "opacity-40" : undefined,
                )}
              >
                <Text numberOfLines={1} className="font-goat-semibold text-sm text-screen">
                  {submitting
                    ? gt("Confirming…")
                    : props.request.kind === "mesh_join"
                      ? gt("Approve with Biometrics")
                      : gt("Approve Temporary Web Access")}
                </Text>
              </Pressable>
            </View>
          </>
        )}
      </ScrollView>
    </ModalSheet>
  );
}
