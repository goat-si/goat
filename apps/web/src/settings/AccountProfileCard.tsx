// Modular Account Profile & Identity Card extracted from AccountSettingsPage.tsx.
import { useState, type CSSProperties } from "react";
import { CheckIcon, CopyIcon, RefreshCwIcon, ShieldCheckIcon, UserRoundIcon } from "../solarEntry.ts";
import { HostErrorText } from "../i18n/HostErrorText";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import { AccountSignInSheet, sanitizeExternalUrl, type AccountSignInFlow } from "./AccountSignInSheet.tsx";
import { OnboardingDiagnosticsBanner } from "./onboarding/OnboardingDiagnosticsBanner.tsx";
import { SettingsSkeleton } from "./SettingsPageShell.tsx";
import type { DeleteAccountStep } from "../auth/cloudAccountManage.ts";
import {
  CARD_STYLE,
  CardHeader,
  MONO_TEXT,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SUBTLE_BOX_STYLE,
  SettingRow,
  StatusPill,
  disabledStyle,
  type PillTone,
} from "./projects/styles.tsx";

export interface AccountPlanSummary {
  readonly name: string;
  readonly entitlements?: ReadonlyArray<string>;
}

export interface AccountProfile {
  readonly accountId: string;
  readonly displayName: string;
  readonly email?: string | null;
  readonly provider?: string | null;
  readonly avatarUrl?: string | null;
  readonly plan?: AccountPlanSummary | null;
  readonly signedInAt?: string | null;
}

export type AccountSessionState =
  | { readonly status: "loading" }
  | { readonly status: "signed_out"; readonly localOnly: boolean; readonly error?: string | null }
  | { readonly status: "signing_in"; readonly flow: AccountSignInFlow }
  | { readonly status: "signed_in"; readonly profile: AccountProfile }
  | { readonly status: "disconnected"; readonly lastKnownProfile?: AccountProfile | null; readonly message?: string | null }
  | { readonly status: "unavailable"; readonly localOnly: boolean; readonly reason?: string | null };

export type EffectiveAccountState = AccountSessionState | { readonly status: "planned" };

interface PillMeta {
  readonly tone: PillTone;
  readonly dot: boolean;
  readonly labelKey: WebTranslationKey;
}

const INLINE_CONTENT: CSSProperties = { display: "inline-flex", alignItems: "center", gap: 6 };
const ACTION_ROW: CSSProperties = { display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" };
const ROW_BETWEEN: CSSProperties = { display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" };
const STACK_2: CSSProperties = { display: "flex", flexDirection: "column", gap: 2, minWidth: 0 };
const STACK_4: CSSProperties = { display: "flex", flexDirection: "column", gap: 4, minWidth: 0 };
const STACK_12: CSSProperties = { display: "flex", flexDirection: "column", gap: 12, paddingTop: 4 };
const ICON_CIRCLE_40: CSSProperties = {
  width: 40,
  height: 40,
  borderRadius: "50%",
  border: "1px solid var(--goat2-border)",
  backgroundColor: "var(--goat2-surface-muted)",
  display: "flex",
  alignItems: "center",
  justifyContent: "center",
  flexShrink: 0,
};
const ALERT_BOX_STYLE: CSSProperties = {
  backgroundColor: "var(--goat2-surface-subtle)",
  border: "1px solid var(--goat2-danger-border)",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  padding: "8px 12px",
  ...text(12, "var(--signal-danger, var(--goat2-danger))"),
};
const NOTICE_BOX_STYLE: CSSProperties = {
  backgroundColor: "var(--goat2-surface-subtle)",
  border: "1px solid var(--goat2-border-strong)",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  padding: "10px 12px",
  display: "flex",
  flexDirection: "column",
  gap: 6,
};
const PLAN_NAME_STYLE: CSSProperties = {
  backgroundColor: "var(--surface-code-well)",
  border: "1px solid var(--border-subtle)",
  borderRadius: "var(--radius-row)",
  padding: "2px 9px",
  whiteSpace: "nowrap",
  ...text(12, MUTED, 500),
};
const ENTITLEMENT_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  gap: 5,
  ...text(12, MUTED),
};
const ICON_BUTTON: CSSProperties = {
  backgroundColor: "transparent",
  border: "1px solid var(--goat2-border)",
  borderRadius: "var(--radius-mark)",
  cursor: "pointer",
  padding: "3px 7px",
  display: "inline-flex",
  alignItems: "center",
  gap: 4,
  ...text(12, MUTED, 500),
};
const MAX_AVATAR_DATA_URL_LENGTH = 262_144;
const RASTER_DATA_IMAGE_RE = /^data:image\/(?:png|jpeg|gif|webp);base64,[A-Za-z0-9+/=]+$/i;

function EyeToggleIcon({ revealed }: { readonly revealed: boolean }) {
  return (
    <svg width={12} height={12} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7Z" />
      <circle cx={12} cy={12} r={3} />
      {revealed ? <path d="M3 3l18 18" /> : null}
    </svg>
  );
}

function twoInitials(source: string, splitter: RegExp): string {
  const parts = source.split(splitter).filter((part) => part.length > 0);
  if (parts.length >= 2) {
    const combined = `${Array.from(parts[0] ?? "")[0] ?? ""}${Array.from(parts[parts.length - 1] ?? "")[0] ?? ""}`.toUpperCase();
    if (combined.length > 0) return combined;
  }
  return Array.from(source).slice(0, 2).join("").toUpperCase();
}

export function getAccountInitials(displayName: string, email?: string | null): string {
  const trimmedName = displayName.trim();
  if (trimmedName.length > 0) return twoInitials(trimmedName, /\s+/);
  const trimmedEmail = email?.trim() ?? "";
  if (trimmedEmail.length > 0) return twoInitials(trimmedEmail.split("@")[0] ?? "", /[._+-]+/);
  return "";
}

export function sanitizeAvatarUrl(url: string | null | undefined): string | null {
  if (!url) return null;
  const trimmed = url.trim();
  if (trimmed.length === 0) return null;
  if (trimmed.length <= MAX_AVATAR_DATA_URL_LENGTH && RASTER_DATA_IMAGE_RE.test(trimmed)) return trimmed;
  return sanitizeExternalUrl(trimmed);
}

export function maskAccountId(accountId: string): string {
  const trimmed = accountId.trim();
  if (trimmed.length <= 10) return trimmed;
  const prefix = trimmed.slice(0, Math.min(5, trimmed.length - 4));
  const suffix = trimmed.slice(-4);
  return `${prefix}••••${suffix}`;
}

function formatProviderName(provider: string | null | undefined, webT: ReturnType<typeof useWebT>): string {
  switch ((provider ?? "").trim().toLowerCase()) {
    case "google":
      return webT("settings.account.providerGoogle");
    case "github":
      return webT("settings.account.providerGithub");
    case "apple":
      return webT("settings.account.providerApple");
    default:
      return webT("settings.account.providerGoogle");
  }
}

function statusPillMeta(session: EffectiveAccountState, deletionPending: boolean): PillMeta {
  if (deletionPending) {
    return { tone: "danger", dot: true, labelKey: "settings.account.deletionPendingBadge" };
  }
  switch (session.status) {
    case "planned":
      return { tone: "muted", dot: false, labelKey: "settings.account.plannedBadge" };
    case "signed_in":
      return { tone: "ready", dot: true, labelKey: "settings.account.signedInBadge" };
    case "signing_in":
      return session.flow.expired === true
        ? { tone: "warn", dot: true, labelKey: "authGate.codeExpired" }
        : { tone: "info", dot: true, labelKey: "settings.account.signingInBadge" };
    case "loading":
      return { tone: "info", dot: true, labelKey: "settings.account.loadingBadge" };
    case "disconnected":
      return { tone: "warn", dot: true, labelKey: "settings.account.disconnectedBadge" };
    case "signed_out":
      return {
        tone: "muted",
        dot: true,
        labelKey: session.localOnly ? "settings.account.localOnlyBadge" : "settings.account.signedOutBadge",
      };
    case "unavailable":
      return {
        tone: "muted",
        dot: true,
        labelKey: session.localOnly ? "settings.account.localOnlyBadge" : "settings.account.unavailableBadge",
      };
  }
}

function AccountAvatar({
  displayName,
  email,
  avatarUrl,
  size = 44,
}: {
  readonly displayName: string;
  readonly email?: string | null | undefined;
  readonly avatarUrl?: string | null | undefined;
  readonly size?: number;
}) {
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const safeAvatarUrl = sanitizeAvatarUrl(avatarUrl);
  if (safeAvatarUrl !== null && failedUrl !== safeAvatarUrl) {
    return (
      <img
        src={safeAvatarUrl}
        alt={displayName}
        referrerPolicy="no-referrer"
        data-account-avatar-image=""
        onError={() => setFailedUrl(safeAvatarUrl)}
        style={{
          width: size,
          height: size,
          borderRadius: "50%",
          objectFit: "cover",
          border: "1px solid var(--goat2-border)",
          backgroundColor: "var(--goat2-surface-muted)",
          flexShrink: 0,
        }}
      />
    );
  }
  const initials = getAccountInitials(displayName, email);
  return (
    <div
      aria-hidden="true"
      data-account-avatar-fallback=""
      style={{ ...ICON_CIRCLE_40, width: size, height: size, ...text(14, INK, 600) }}
    >
      {initials.length > 0 ? initials : <UserRoundIcon size={Math.round(size * 0.45)} style={{ color: MUTED }} />}
    </div>
  );
}

function AccountNoticeBlock({
  title,
  detail,
  marker,
}: {
  readonly title: string;
  readonly detail: string;
  readonly marker?: "planned" | undefined;
}) {
  return (
    <div
      {...(marker === "planned" ? { "data-account-cloud-planned": "" } : {})}
      style={{ display: "flex", alignItems: "flex-start", gap: 12 }}
    >
      <div aria-hidden="true" style={ICON_CIRCLE_40}>
        <UserRoundIcon size={18} style={{ color: MUTED }} />
      </div>
      <div style={STACK_4}>
        <div style={text(14, INK, 600)}>{title}</div>
        <p style={{ ...text(12, MUTED), margin: 0 }}>{detail}</p>
      </div>
    </div>
  );
}

export interface AccountProfileCardProps {
  readonly title: string;
  readonly effectiveSession: EffectiveAccountState;
  readonly deletionPending: boolean;
  readonly deletionHold: boolean;
  readonly meshBound: boolean;
  readonly deletedNotice: {
    readonly message: string | null;
    readonly partialWarnings: ReadonlyArray<DeleteAccountStep>;
    readonly meshStillBound: boolean;
  } | null;
  readonly onDismissDeletedNotice?: (() => void) | undefined;
  readonly busy: boolean;
  readonly signingIn: boolean;
  readonly signingOut: boolean;
  readonly actionError: string | null;
  readonly onDismissActionError?: (() => void) | undefined;
  readonly hasLocalOnlyControl: boolean;
  readonly canCancelSignIn: boolean;
  readonly onStartSignIn?: (() => void) | undefined;
  /** "Generate new code" once the device code expired (#5612). */
  readonly onRestartSignIn?: (() => void) | undefined;
  readonly onCancelSignIn?: (() => void) | undefined;
  readonly onSignOut?: ((displayName: string) => void) | undefined;
  readonly onRetry?: (() => void) | undefined;
  readonly onContinueLocalOnly?: ((enabled: boolean) => void) | undefined;
  readonly onOpenExternalUrl?: ((url: string) => void) | undefined;
  readonly onOpenSignInPage?: ((url: string) => void) | undefined;
}

export function AccountProfileCard({
  title,
  effectiveSession,
  deletionPending,
  deletionHold,
  meshBound,
  deletedNotice,
  onDismissDeletedNotice,
  busy,
  signingIn,
  signingOut,
  actionError,
  onDismissActionError,
  hasLocalOnlyControl,
  canCancelSignIn,
  onStartSignIn,
  onRestartSignIn,
  onCancelSignIn,
  onSignOut,
  onRetry,
  onContinueLocalOnly,
  onOpenExternalUrl,
  onOpenSignInPage,
}: AccountProfileCardProps) {
  const webT = useWebT();
  const [revealAccountId, setRevealAccountId] = useState(false);
  const [copiedId, setCopiedId] = useState(false);
  const pill = statusPillMeta(effectiveSession, deletionPending);

  const handleCopyAccountId = (accountId: string) => {
    if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) return;
    void navigator.clipboard.writeText(accountId).then(() => {
      setCopiedId(true);
      setTimeout(() => setCopiedId(false), 1800);
    }).catch(() => undefined);
  };

  return (
    <section aria-label={title} data-account-profile-card="" style={CARD_STYLE}>
      <CardHeader
        title={title}
        action={<StatusPill label={webT(pill.labelKey)} tone={pill.tone} dot={pill.dot} />}
      />

      {effectiveSession.status === "planned" && (
        <AccountNoticeBlock
          marker="planned"
          title={webT("settings.account.cloudPlannedTitle")}
          detail={webT("settings.account.cloudPlannedDetail")}
        />
      )}

      {effectiveSession.status === "loading" && (
        <SettingsSkeleton
          compact
          rows={2}
          label={webT("settings.account.loadingDetail")}
          dataAttr={{ "data-account-loading": "" }}
        />
      )}

      {effectiveSession.status === "signed_in" && (
        <>
          <div style={ROW_BETWEEN}>
            <div style={{ display: "flex", alignItems: "center", gap: 12, minWidth: 0, flex: "1 1 240px" }}>
              <AccountAvatar
                displayName={effectiveSession.profile.displayName}
                email={effectiveSession.profile.email}
                avatarUrl={effectiveSession.profile.avatarUrl}
              />
              <div style={STACK_2}>
                <div style={{ ...text(15, INK, 600), overflowWrap: "anywhere" }}>
                  {effectiveSession.profile.displayName}
                </div>
                {effectiveSession.profile.email ? (
                  <div style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>
                    {effectiveSession.profile.email}
                  </div>
                ) : null}
              </div>
            </div>
            {onSignOut ? (
              <button
                type="button"
                data-account-sign-out=""
                disabled={busy}
                onClick={() => onSignOut(effectiveSession.profile.displayName)}
                style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
              >
                {signingOut ? webT("settings.account.signingOutAction") : webT("settings.account.signOutAction")}
              </button>
            ) : null}
          </div>

          <div style={STACK_12}>
            <SettingRow label={webT("settings.account.accountIdLabel")} first>
              <div style={{ display: "inline-flex", alignItems: "center", gap: 6, flexWrap: "wrap", justifyContent: "flex-end" }}>
                <span data-account-id="" style={{ ...text(12, INK), ...MONO_TEXT }}>
                  {revealAccountId ? effectiveSession.profile.accountId : maskAccountId(effectiveSession.profile.accountId)}
                </span>
                <button
                  type="button"
                  data-account-id-toggle=""
                  aria-label={webT(revealAccountId ? "settings.account.hideAccountIdAction" : "settings.account.showAccountIdAction")}
                  onClick={() => setRevealAccountId((v) => !v)}
                  style={ICON_BUTTON}
                >
                  <EyeToggleIcon revealed={revealAccountId} />
                </button>
                <button
                  type="button"
                  data-account-id-copy=""
                  aria-label={webT("settings.account.copyAccountIdAction")}
                  onClick={() => handleCopyAccountId(effectiveSession.profile.accountId)}
                  style={ICON_BUTTON}
                >
                  {copiedId ? <CheckIcon size={12} /> : <CopyIcon size={12} />}
                  <span>{webT(copiedId ? "settings.account.copiedAction" : "settings.account.copyIdShort")}</span>
                </button>
              </div>
            </SettingRow>
            {effectiveSession.profile.email ? (
              <SettingRow label={webT("settings.account.emailLabel")}>
                <span data-account-email="" style={{ ...text(13, INK), overflowWrap: "anywhere" }}>
                  {effectiveSession.profile.email}
                </span>
              </SettingRow>
            ) : null}
            {effectiveSession.profile.provider ? (
              <SettingRow label={webT("settings.account.providerLabel")}>
                <span data-account-provider="" style={text(13, INK, 500)}>
                  {formatProviderName(effectiveSession.profile.provider, webT)}
                </span>
              </SettingRow>
            ) : null}
            {effectiveSession.profile.plan ? (
              <SettingRow label={webT("settings.account.planLabel")}>
                <span data-account-plan="" style={PLAN_NAME_STYLE}>{effectiveSession.profile.plan.name}</span>
              </SettingRow>
            ) : null}
            {effectiveSession.profile.plan?.entitlements && effectiveSession.profile.plan.entitlements.length > 0 ? (
              <SettingRow label={webT("settings.account.entitlementsLabel")}>
                <div data-account-entitlements="" style={{ display: "flex", alignItems: "center", gap: 12, flexWrap: "wrap" }}>
                  {effectiveSession.profile.plan.entitlements.map((entitlement) => (
                    <span key={entitlement} style={ENTITLEMENT_STYLE}>
                      <ShieldCheckIcon size={12} style={{ color: MUTED, flexShrink: 0 }} />
                      <span>{entitlement}</span>
                    </span>
                  ))}
                </div>
              </SettingRow>
            ) : null}
            <SettingRow label={webT("settings.account.meshBindingLabel")}>
              <StatusPill
                label={webT(meshBound ? "settings.account.meshBoundBadge" : "settings.account.meshUnboundBadge")}
                tone={meshBound ? "ready" : "muted"}
                dot={meshBound}
              />
            </SettingRow>
          </div>
          {onSignOut ? (
            <p style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.account.signOutDeviceNote")}</p>
          ) : null}
        </>
      )}

      {effectiveSession.status === "signing_in" && (
        <AccountSignInSheet
          flow={effectiveSession.flow}
          busy={busy}
          error={actionError}
          onCancel={canCancelSignIn ? onCancelSignIn : undefined}
          onOpenExternalUrl={onOpenExternalUrl}
          onRestart={onRestartSignIn}
          onOpenSignInPage={onOpenSignInPage}
        />
      )}

      {effectiveSession.status === "signed_out" && (
        <>
          {deletedNotice ? (
            <div role="status" data-account-deleted-notice="" style={NOTICE_BOX_STYLE}>
              <div style={ROW_BETWEEN}>
                <span style={text(13, INK, 600)}>{webT("settings.account.deletedBannerTitle")}</span>
                {onDismissDeletedNotice ? (
                  <button type="button" onClick={onDismissDeletedNotice} style={ICON_BUTTON}>
                    {webT("settings.account.dismissNoticeAction")}
                  </button>
                ) : null}
              </div>
              <p style={{ ...text(12, MUTED), margin: 0 }}>{webT("settings.account.deletedBannerDetail")}</p>
              {deletedNotice.partialWarnings.length > 0 ? (
                <div data-account-deleted-warnings="" style={STACK_4}>
                  <div style={text(12, "var(--signal-danger, var(--goat2-danger))", 500)}>
                    {webT("settings.account.deletedPartialWarningsTitle")}
                  </div>
                  {deletedNotice.partialWarnings.map((warn) => (
                    <div key={warn.step} style={text(12, MUTED)}>
                      {warn.step}: {warn.detail ?? warn.status}
                    </div>
                  ))}
                  {deletedNotice.meshStillBound ? (
                    <div style={text(12, MUTED)}>{webT("settings.account.deletedMeshStillBoundNote")}</div>
                  ) : null}
                </div>
              ) : null}
            </div>
          ) : null}
          {deletionHold && !deletionPending ? (
            <div data-account-deletion-hold-note="" style={SUBTLE_BOX_STYLE}>
              <span style={text(12, MUTED)}>{webT("settings.account.deletionHoldInfo")}</span>
            </div>
          ) : null}
          {!deletionPending ? (
            <AccountNoticeBlock
              title={webT(effectiveSession.localOnly ? "settings.account.localOnlyTitle" : "settings.account.signedOutTitle")}
              detail={webT(effectiveSession.localOnly ? "settings.account.localOnlyDetail" : "settings.account.signedOutDetail")}
            />
          ) : null}
          {effectiveSession.error ? (
            <div role="alert" data-account-session-error="" style={ALERT_BOX_STYLE}>
              <HostErrorText message={effectiveSession.error} />
            </div>
          ) : null}
          {!deletionPending && (onStartSignIn || (hasLocalOnlyControl && !effectiveSession.localOnly)) ? (
            <div style={ACTION_ROW}>
              {onStartSignIn ? (
                <button
                  type="button"
                  data-account-sign-in=""
                  disabled={busy}
                  onClick={onStartSignIn}
                  style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy) }}
                >
                  {signingIn ? webT("settings.account.signingInAction") : webT("settings.account.signInAction")}
                </button>
              ) : null}
              {hasLocalOnlyControl && !effectiveSession.localOnly && onContinueLocalOnly ? (
                <button
                  type="button"
                  data-account-continue-local=""
                  disabled={busy}
                  onClick={() => onContinueLocalOnly(true)}
                  style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
                >
                  {webT("settings.account.continueLocalAction")}
                </button>
              ) : null}
            </div>
          ) : null}
        </>
      )}

      {effectiveSession.status === "disconnected" && (
        <>
          <div style={STACK_4}>
            <div style={text(14, INK, 600)}>{webT("settings.account.disconnectedTitle")}</div>
            <p style={{ ...text(12, MUTED), margin: 0 }}>
              {effectiveSession.message ?? webT("settings.account.disconnectedDetail")}
            </p>
          </div>
          {effectiveSession.lastKnownProfile ? (
            <div data-account-last-known="" style={{ ...SUBTLE_BOX_STYLE, flexDirection: "row", alignItems: "center", gap: 10 }}>
              <AccountAvatar
                displayName={effectiveSession.lastKnownProfile.displayName}
                email={effectiveSession.lastKnownProfile.email}
                avatarUrl={effectiveSession.lastKnownProfile.avatarUrl}
                size={34}
              />
              <div style={STACK_2}>
                <div style={{ ...text(13, INK, 500), overflowWrap: "anywhere" }}>
                  {effectiveSession.lastKnownProfile.displayName}
                </div>
                {effectiveSession.lastKnownProfile.email ? (
                  <div style={{ ...text(12, MUTED), overflowWrap: "anywhere" }}>
                    {effectiveSession.lastKnownProfile.email}
                  </div>
                ) : null}
              </div>
            </div>
          ) : null}
          {onRetry ? (
            <div style={ACTION_ROW}>
              <button
                type="button"
                data-account-retry=""
                disabled={busy}
                onClick={onRetry}
                style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
              >
                <span style={INLINE_CONTENT}>
                  <RefreshCwIcon size={13} />
                  <span>{webT("settings.account.retryAction")}</span>
                </span>
              </button>
            </div>
          ) : null}
        </>
      )}

      {effectiveSession.status === "unavailable" && (
        <>
          <AccountNoticeBlock
            title={webT(effectiveSession.localOnly ? "settings.account.localOnlyTitle" : "settings.account.signedOutTitle")}
            detail={
              effectiveSession.localOnly
                ? webT("settings.account.localOnlyDetail")
                : (effectiveSession.reason ?? webT("settings.account.unavailableDetail"))
            }
          />
          {hasLocalOnlyControl && !effectiveSession.localOnly && onContinueLocalOnly ? (
            <div style={ACTION_ROW}>
              <button
                type="button"
                data-account-continue-local=""
                disabled={busy}
                onClick={() => onContinueLocalOnly(true)}
                style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
              >
                {webT("settings.account.continueLocalAction")}
              </button>
            </div>
          ) : null}
        </>
      )}

      {actionError && effectiveSession.status !== "signing_in" ? (
        <OnboardingDiagnosticsBanner
          error={actionError}
          stage="auth"
          primaryDataAttr="data-account-action-error"
          preserveRawMessage
          onDismiss={onDismissActionError}
        />
      ) : null}
    </section>
  );
}
