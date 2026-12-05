import { useEffect, useState } from "react";
import { useWebLocale, useWebT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import {
  CARD_STYLE,
  MONO_TEXT,
  SECONDARY_BUTTON,
  SettingRow,
  StatusPill,
  SUBTLE_BOX_STYLE,
  disabledStyle,
  type PillTone,
} from "./projects/styles.tsx";

export type PasskeyPlatform = "mac_os" | "windows" | "linux" | "unsupported";

export interface PasskeyBackendStatus {
  readonly available: boolean;
  readonly platform: PasskeyPlatform;
  readonly supportsAssertion: boolean;
  readonly supportsRegistration: boolean;
  readonly requiresUserPresence: boolean;
  readonly unavailableReason: string | null;
}

export type PasskeyOperationKind = "assert" | "register";

export type PasskeyPromptPhase =
  | "pending_presence"
  | "blocked_origin"
  | "cancelled"
  | "timed_out"
  | "unavailable"
  | "completed";

export interface PasskeyRuntimePromptState {
  readonly requestId: string;
  readonly operation: PasskeyOperationKind;
  readonly rpId: string;
  readonly origin: string;
  readonly phase: PasskeyPromptPhase;
  readonly requiresUserPresence: boolean;
  readonly startedAt: string;
  readonly settledAt: string | null;
  readonly detail: string | null;
}

export interface DesktopPasskeyStateSnapshot {
  readonly status: PasskeyBackendStatus;
  readonly activePrompt: PasskeyRuntimePromptState | null;
}

export interface DesktopPasskeysBridge {
  readonly getStatus: () => Promise<DesktopPasskeyStateSnapshot>;
  readonly cancel: (requestId?: string) => Promise<{ readonly cancelled: boolean }>;
  readonly onState: (listener: (state: DesktopPasskeyStateSnapshot) => void) => () => void;
}

interface DesktopBridgeWithPasskeys {
  readonly platform?: string;
  readonly passkeys?: DesktopPasskeysBridge;
}

function readWindowDesktopBridge(): DesktopBridgeWithPasskeys | null {
  if (typeof window === "undefined") return null;
  const candidate = (window as { readonly goat2Desktop?: DesktopBridgeWithPasskeys }).goat2Desktop;
  return candidate ?? null;
}

function mapPlatformString(rawPlatform: string | undefined): PasskeyPlatform {
  if (rawPlatform === "darwin" || rawPlatform === "mac_os") return "mac_os";
  if (rawPlatform === "win32" || rawPlatform === "windows") return "windows";
  if (rawPlatform === "linux") return "linux";
  return "unsupported";
}

function defaultUnavailableStatus(platform: PasskeyPlatform): PasskeyBackendStatus {
  return {
    available: false,
    platform,
    supportsAssertion: false,
    supportsRegistration: false,
    requiresUserPresence: true,
    unavailableReason: null,
  };
}

function platformKey(platform: PasskeyPlatform): WebTranslationKey {
  switch (platform) {
    case "mac_os":
      return "passkeys.platform.mac_os";
    case "windows":
      return "passkeys.platform.windows";
    case "linux":
      return "passkeys.platform.linux";
    default:
      return "passkeys.platform.unsupported";
  }
}

function unavailableFallbackKey(platform: PasskeyPlatform): WebTranslationKey {
  switch (platform) {
    case "mac_os":
      return "passkeys.unavailableFallback.mac_os";
    case "windows":
      return "passkeys.unavailableFallback.windows";
    case "linux":
      return "passkeys.unavailableFallback.linux";
    default:
      return "passkeys.unavailableFallback.unsupported";
  }
}

function phaseTone(phase: PasskeyPromptPhase): PillTone {
  switch (phase) {
    case "pending_presence":
      return "info";
    case "completed":
      return "ready";
    case "blocked_origin":
      return "danger";
    case "cancelled":
    case "timed_out":
    case "unavailable":
      return "warn";
  }
}

function phaseLabelKey(phase: PasskeyPromptPhase): WebTranslationKey {
  switch (phase) {
    case "pending_presence":
      return "passkeys.dock.phase.pending_presence";
    case "blocked_origin":
      return "passkeys.dock.phase.blocked_origin";
    case "cancelled":
      return "passkeys.dock.phase.cancelled";
    case "timed_out":
      return "passkeys.dock.phase.timed_out";
    case "unavailable":
      return "passkeys.dock.phase.unavailable";
    case "completed":
      return "passkeys.dock.phase.completed";
  }
}

function phaseGuidanceKey(phase: PasskeyPromptPhase): WebTranslationKey {
  switch (phase) {
    case "pending_presence":
      return "passkeys.dock.guidance.pending_presence";
    case "blocked_origin":
      return "passkeys.dock.guidance.blocked_origin";
    case "cancelled":
      return "passkeys.dock.guidance.cancelled";
    case "timed_out":
      return "passkeys.dock.guidance.timed_out";
    case "unavailable":
      return "passkeys.dock.guidance.unavailable";
    case "completed":
      return "passkeys.dock.guidance.completed";
  }
}

function matchCanonicalPasskeyReasonKey(raw: string): WebTranslationKey | null {
  const normalized = raw.trim().toLowerCase().replace(/\.+$/, "");
  if (normalized.length === 0) return null;

  if (
    normalized.includes("helper is not installed") ||
    normalized.includes("helper not installed")
  ) {
    return "passkeys.reason.helperNotInstalled";
  }
  if (
    normalized.includes("bridge socket is not running") ||
    normalized.includes("waiting for macos passkey bridge socket")
  ) {
    return "passkeys.reason.bridgeSocketNotRunning";
  }
  if (normalized.includes("bridge is not configured")) {
    return "passkeys.reason.bridgeNotConfigured";
  }
  if (normalized.includes("bridge is not ready")) {
    return "passkeys.reason.bridgeNotReady";
  }
  if (normalized.includes("disabled on this host")) {
    return "passkeys.reason.disabledOnHost";
  }
  if (
    normalized.includes("not supported on windows") ||
    normalized.includes("not configured on windows")
  ) {
    return "passkeys.reason.unsupportedWindows";
  }
  if (
    normalized.includes("not supported on linux") ||
    normalized.includes("not available on linux")
  ) {
    return "passkeys.reason.unsupportedLinux";
  }
  if (normalized.includes("not supported on")) {
    return "passkeys.reason.unsupportedPlatform";
  }
  if (normalized.includes("client disconnected")) {
    return "passkeys.reason.clientDisconnected";
  }
  if (normalized.includes("cancelled") || normalized.includes("canceled")) {
    return "passkeys.reason.userCancelled";
  }
  if (normalized.includes("timed out")) {
    return "passkeys.reason.timedOut";
  }
  if (normalized.includes("blocked for automation") || normalized.includes("blocked origin")) {
    return "passkeys.reason.blockedOrigin";
  }
  if (normalized.includes("already awaiting user presence")) {
    return "passkeys.reason.busyPresence";
  }
  if (
    normalized.includes("failed to start macos passkey helper") ||
    normalized.includes("failed to execute macos passkey helper") ||
    normalized.includes("helper output exceeded size limit") ||
    normalized.includes("passkey ceremony failed") ||
    normalized.includes("native executor returned an invalid response")
  ) {
    return "passkeys.reason.bridgeFailed";
  }
  return null;
}

function fallbackDetailKeyForPhase(phase: PasskeyPromptPhase): WebTranslationKey {
  switch (phase) {
    case "blocked_origin":
      return "passkeys.reason.blockedOrigin";
    case "cancelled":
      return "passkeys.reason.userCancelled";
    case "timed_out":
      return "passkeys.reason.timedOut";
    default:
      return "passkeys.reason.bridgeFailed";
  }
}

function resolveLocalizedUnavailableReason(
  rawReason: string | null,
  platform: PasskeyPlatform,
  locale: WebLocale,
  webT: (key: WebTranslationKey) => string,
): string {
  const trimmed = rawReason?.trim() ?? "";
  if (trimmed.length === 0) {
    return webT(unavailableFallbackKey(platform));
  }
  const canonicalKey = matchCanonicalPasskeyReasonKey(trimmed);
  if (canonicalKey !== null) {
    return webT(canonicalKey);
  }
  // The host's raw reason is English: other languages show the translated fallback.
  if (locale !== "en") {
    return webT(unavailableFallbackKey(platform));
  }
  return trimmed;
}

function resolveLocalizedPromptDetail(
  rawDetail: string | null,
  phase: PasskeyPromptPhase,
  locale: WebLocale,
  webT: (key: WebTranslationKey) => string,
): string | null {
  const trimmed = rawDetail?.trim() ?? "";
  if (trimmed.length === 0) return null;
  const canonicalKey = matchCanonicalPasskeyReasonKey(trimmed);
  if (canonicalKey !== null) {
    return webT(canonicalKey);
  }
  if (locale !== "en") {
    return webT(fallbackDetailKeyForPhase(phase));
  }
  return trimmed;
}

export interface PasskeysStatusRowProps {
  readonly status?: PasskeyBackendStatus;
  readonly bridge?: DesktopPasskeysBridge | null;
}

/**
 * Strictly read-only Settings status row describing the native OS passkey bridge state.
 * Never renders edit controls or raw WebAuthn credential material.
 */
export function PasskeysStatusRow({ status, bridge }: PasskeysStatusRowProps = {}) {
  const locale = useWebLocale();
  const webT = useWebT();
  const desktopBridge = bridge !== undefined ? bridge : (readWindowDesktopBridge()?.passkeys ?? null);
  const initialPlatform = mapPlatformString(readWindowDesktopBridge()?.platform);

  const [loadedStatus, setLoadedStatus] = useState<PasskeyBackendStatus>(() =>
    defaultUnavailableStatus(initialPlatform),
  );

  // oxlint-disable-next-line goat/react-effect-budget -- subscribes to desktop preload passkey status updates when status prop is not directly supplied
  useEffect(() => {
    if (status !== undefined || desktopBridge === null) return;
    let active = true;
    void desktopBridge
      .getStatus()
      .then((snapshot) => {
        if (!active) return;
        setLoadedStatus(snapshot.status);
      })
      .catch(() => {
        if (!active) return;
        setLoadedStatus(defaultUnavailableStatus(initialPlatform));
      });
    const unsubscribe = desktopBridge.onState((snapshot) => {
      if (!active) return;
      setLoadedStatus(snapshot.status);
    });
    return () => {
      active = false;
      unsubscribe();
    };
  }, [status, desktopBridge, initialPlatform]);

  const activeStatus = status ?? loadedStatus;
  const unavailableText = !activeStatus.available
    ? resolveLocalizedUnavailableReason(
        activeStatus.unavailableReason,
        activeStatus.platform,
        locale,
        webT,
      )
    : null;

  return (
    <section
      data-passkeys-status-row=""
      aria-label={webT("passkeys.sectionTitle")}
      style={CARD_STYLE}
    >
      <div
        style={{
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: 12,
          flexWrap: "wrap",
        }}
      >
        <div style={{ minWidth: 0, display: "flex", flexDirection: "column", gap: 2 }}>
          <h2 style={{ ...text(14, INK, 600), margin: 0 }}>{webT("passkeys.sectionTitle")}</h2>
          <p style={{ ...text(12, MUTED), margin: 0, maxWidth: "65ch" }}>
            {webT("passkeys.sectionSubtitle")}
          </p>
        </div>
        <StatusPill
          dot
          tone={activeStatus.available ? "ready" : "muted"}
          label={
            activeStatus.available
              ? webT("passkeys.status.ready")
              : webT("passkeys.status.unavailable")
          }
        />
      </div>

      <SettingRow
        first
        label={webT("passkeys.platformLabel")}
        description={webT(platformKey(activeStatus.platform))}
      >
        {activeStatus.requiresUserPresence ? (
          <StatusPill
            dot
            tone={activeStatus.available ? "info" : "muted"}
            label={webT("passkeys.presenceRequired")}
          />
        ) : null}
        <StatusPill
          dot
          tone={activeStatus.supportsAssertion ? "ready" : "muted"}
          label={`${webT("passkeys.capability.assertion")}: ${
            activeStatus.supportsAssertion
              ? webT("passkeys.capability.supported")
              : webT("passkeys.capability.notSupported")
          }`}
        />
        <StatusPill
          dot
          tone={activeStatus.supportsRegistration ? "ready" : "muted"}
          label={`${webT("passkeys.capability.registration")}: ${
            activeStatus.supportsRegistration
              ? webT("passkeys.capability.supported")
              : webT("passkeys.capability.notSupported")
          }`}
        />
      </SettingRow>

      {unavailableText ? (
        <div
          data-passkeys-unavailable-reason=""
          style={{
            ...SUBTLE_BOX_STYLE,
            padding: "8px 12px",
          }}
        >
          <p style={{ ...text(12, MUTED), margin: 0 }}>{unavailableText}</p>
        </div>
      ) : null}

      <p style={{ ...text(11, FAINT), margin: 0 }}>{webT("passkeys.readOnlyNote")}</p>
    </section>
  );
}

export interface PasskeyRuntimeDockCardProps {
  readonly prompt: PasskeyRuntimePromptState;
  readonly onCancel?: (requestId: string) => void | Promise<void>;
  readonly cancelling?: boolean;
}

/**
 * Runtime dock card presenting an active or recently settled OS passkey ceremony without exposing
 * any challenge, signature, or credential material.
 */
export function PasskeyRuntimeDockCard({
  prompt,
  onCancel,
  cancelling = false,
}: PasskeyRuntimeDockCardProps) {
  const locale = useWebLocale();
  const webT = useWebT();
  const operationLabel =
    prompt.operation === "register"
      ? webT("passkeys.operation.register")
      : webT("passkeys.operation.assert");
  const isActive = prompt.phase === "pending_presence";
  const isDanger = prompt.phase === "blocked_origin";
  const localizedDetail =
    prompt.phase !== "pending_presence" && prompt.phase !== "completed"
      ? resolveLocalizedPromptDetail(prompt.detail, prompt.phase, locale, webT)
      : null;

  return (
    <section
      data-passkey-dock-card=""
      data-passkey-phase={prompt.phase}
      role={isDanger ? "alert" : "status"}
      aria-live={isDanger ? "assertive" : "polite"}
      style={{
        ...CARD_STYLE,
        ...(isDanger ? { border: "1px solid var(--goat2-danger-border, #F2C9C9)" } : {}),
        gap: 10,
      }}
    >
      <div
        style={{
          display: "flex",
          alignItems: "flex-start",
          justifyContent: "space-between",
          gap: 12,
          flexWrap: "wrap",
        }}
      >
        <div style={{ minWidth: 0, display: "flex", flexDirection: "column", gap: 4 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
            <span style={text(13, INK, 600)}>{operationLabel}</span>
            <StatusPill
              dot
              tone={phaseTone(prompt.phase)}
              label={webT(phaseLabelKey(prompt.phase))}
            />
          </div>
          {prompt.requiresUserPresence ? (
            <span style={text(11, MUTED)}>{webT("passkeys.presenceRequired")}</span>
          ) : null}
        </div>

        {isActive && onCancel ? (
          <button
            type="button"
            disabled={cancelling}
            onClick={() => {
              void onCancel(prompt.requestId);
            }}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(cancelling) }}
          >
            {cancelling ? webT("passkeys.dock.cancelling") : webT("passkeys.dock.cancel")}
          </button>
        ) : null}
      </div>

      <div
        style={{
          display: "grid",
          gridTemplateColumns: "repeat(auto-fit, minmax(180px, 1fr))",
          gap: 8,
        }}
      >
        <div style={SUBTLE_BOX_STYLE}>
          <span style={text(11, FAINT, 500)}>{webT("passkeys.dock.rpIdLabel")}</span>
          <span style={{ ...text(12, INK, 500), ...MONO_TEXT }}>{prompt.rpId}</span>
        </div>
        <div style={SUBTLE_BOX_STYLE}>
          <span style={text(11, FAINT, 500)}>{webT("passkeys.dock.originLabel")}</span>
          <span style={{ ...text(12, INK, 500), ...MONO_TEXT }}>{prompt.origin}</span>
        </div>
      </div>

      <div
        data-passkey-dock-guidance=""
        style={{
          ...SUBTLE_BOX_STYLE,
          padding: "8px 12px",
        }}
      >
        <p style={{ ...text(12, MUTED), margin: 0 }}>{webT(phaseGuidanceKey(prompt.phase))}</p>
        {localizedDetail ? (
          <p style={{ ...text(11, FAINT), margin: 0 }}>{localizedDetail}</p>
        ) : null}
      </div>
    </section>
  );
}
