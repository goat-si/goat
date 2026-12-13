import { useState, type CSSProperties, type FormEvent } from "react";
import { HostErrorText } from "../i18n/HostErrorText";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { INK, LINE, MUTED, text } from "../providers/ui.tsx";
import {
  CARD_STYLE,
  CardHeader,
  MONO_TEXT,
  PRIMARY_BUTTON,
  SUBTLE_BOX_STYLE,
  StatusPill,
  disabledStyle,
} from "./projects/styles.tsx";
import { useImeSafeFormProps } from "../ui-state/imeForm.ts";

export type EarlyAccessStatusKind = "waitlist" | "early_access" | "earlyAccess" | "active";
export type EarlyAccessTier = "waitlist" | "free" | "pro" | "ultra" | "team" | "enterprise";

export interface EarlyAccessSummary {
  readonly status: EarlyAccessStatusKind;
  readonly relayAllowed: boolean;
  readonly tier?: EarlyAccessTier | null | undefined;
  readonly hostsUsed?: number | null | undefined;
  readonly maxHosts?: number | null | undefined;
  readonly phonesUsed?: number | null | undefined;
  readonly maxPhones?: number | null | undefined;
  readonly allowProxy?: boolean | undefined;
  readonly monthlyCapBytes?: number | null | undefined;
}

export interface EarlyAccessRedeemOutcome {
  readonly status?: EarlyAccessStatusKind | undefined;
  readonly relayAllowed?: boolean | undefined;
  readonly tier?: EarlyAccessTier | null | undefined;
  readonly hostsUsed?: number | null | undefined;
  readonly maxHosts?: number | null | undefined;
  readonly phonesUsed?: number | null | undefined;
  readonly maxPhones?: number | null | undefined;
  readonly allowProxy?: boolean | undefined;
  readonly monthlyCapBytes?: number | null | undefined;
  readonly message?: string | null | undefined;
}

export interface EarlyAccessRedeemCardProps {
  readonly earlyAccess?: EarlyAccessSummary | null | undefined;
  readonly onRedeemCode?:
    | ((code: string) => Promise<EarlyAccessRedeemOutcome | void> | EarlyAccessRedeemOutcome | void)
    | undefined;
}

const EARLY_ACCESS_CODE_RE = /^GOAT-[A-Z0-9]{4}-[A-Z0-9]{4}$/;
const UNICODE_DASH_RE = /[\u2010-\u2015\u2212\uFE58\uFE63\uFF0D]/gu;
const EMBEDDED_EARLY_ACCESS_RE = /GOAT[-\s]*([A-Z0-9]{4})[-\s]*([A-Z0-9]{4})/;

export function normalizeEarlyAccessCode(raw: string): string {
  const cleaned = raw.replace(UNICODE_DASH_RE, "-").trim().toUpperCase();
  const embedded = EMBEDDED_EARLY_ACCESS_RE.exec(cleaned);
  if (embedded) return `GOAT-${embedded[1]}-${embedded[2]}`;
  return cleaned;
}

export function isValidEarlyAccessCode(raw: string): boolean {
  return EARLY_ACCESS_CODE_RE.test(normalizeEarlyAccessCode(raw));
}

export function formatEarlyAccessInputChange(raw: string): string {
  const bounded = raw.slice(0, 256);
  const normalized = normalizeEarlyAccessCode(bounded);
  return EARLY_ACCESS_CODE_RE.test(normalized) ? normalized : bounded;
}

function isUnlockedStatus(summary: EarlyAccessSummary | null | undefined): boolean {
  if (!summary) return false;
  // Fail closed: goat-cloud GET /v1/early-access/status returns { status: "active", tier: "waitlist",
  // relayAllowed: false } for signed-in waitlist accounts (and relayAllowed: false when admin disables relay).
  if (summary.relayAllowed !== true) return false;
  if (summary.tier === "waitlist") return false;
  return true;
}

function tierBadgeKey(tier: EarlyAccessTier | null | undefined, unlocked: boolean): WebTranslationKey {
  if (!unlocked) return "settings.account.earlyAccessWaitlistBadge";
  switch (tier) {
    case "free":
      return "settings.account.earlyAccessTierFree";
    case "pro":
      return "settings.account.earlyAccessTierPro";
    case "ultra":
      return "settings.account.earlyAccessTierUltra";
    default:
      return "settings.account.earlyAccessActiveBadge";
  }
}

const FORM_ROW: CSSProperties = {
  display: "flex",
  alignItems: "center",
  gap: 8,
  flexWrap: "wrap",
};

const BADGE_ROW: CSSProperties = {
  display: "flex",
  alignItems: "center",
  gap: 6,
  flexWrap: "wrap",
};

const CODE_INPUT_STYLE: CSSProperties = {
  flex: "1 1 200px",
  minWidth: 180,
  height: 34,
  padding: "0 10px",
  borderRadius: 7,
  border: `1px solid ${LINE}`,
  backgroundColor: "var(--goat2-surface, #FFFFFF)",
  letterSpacing: "0.04em",
  textTransform: "uppercase",
  ...MONO_TEXT,
  color: INK,
};

const ERROR_BOX_STYLE: CSSProperties = {
  backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
  border: "1px solid var(--goat2-danger-border, #F2C9C9)",
  borderRadius: 8,
  padding: "8px 12px",
  ...text(12, "var(--goat2-danger, #D83A3A)"),
};

const SUCCESS_BOX_STYLE: CSSProperties = {
  ...SUBTLE_BOX_STYLE,
  borderColor: "var(--goat2-ready-border, #C8E6C9)",
  ...text(12, INK, 500),
};

export function EarlyAccessRedeemCard({ earlyAccess, onRedeemCode }: EarlyAccessRedeemCardProps) {
  const imeForm = useImeSafeFormProps();
  const webT = useWebT();
  const [codeInput, setCodeInput] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [successMessage, setSuccessMessage] = useState<string | null>(null);
  const [localOutcome, setLocalOutcome] = useState<EarlyAccessSummary | null>(null);

  const effective: EarlyAccessSummary | null = localOutcome ?? earlyAccess ?? null;
  const unlocked = isUnlockedStatus(effective);
  const resolvedTier: EarlyAccessTier = unlocked
    ? (effective?.tier && effective.tier !== "waitlist" ? effective.tier : "free")
    : "waitlist";
  const maxHosts = effective?.maxHosts ?? null;
  const maxPhones = effective?.maxPhones ?? null;
  const hostsUsed = effective?.hostsUsed ?? null;
  const phonesUsed = effective?.phonesUsed ?? null;
  const capGib =
    effective?.monthlyCapBytes != null && effective.monthlyCapBytes > 0
      ? Math.max(1, Math.round(effective.monthlyCapBytes / (1024 * 1024 * 1024)))
      : null;
  const unlimitedBoth = unlocked && maxHosts == null && maxPhones == null;
  const hostsCappedUnlimitedPhones = unlocked && maxHosts != null && maxPhones == null;
  const showRedeemForm = Boolean(onRedeemCode) && (!unlocked || resolvedTier !== "ultra");

  const handleSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (submitting || !onRedeemCode) return;
    const normalized = normalizeEarlyAccessCode(codeInput);
    if (!isValidEarlyAccessCode(normalized)) {
      setErrorMessage(webT("settings.account.earlyAccessInvalidFormat"));
      setSuccessMessage(null);
      return;
    }
    setSubmitting(true);
    setErrorMessage(null);
    setSuccessMessage(null);
    await (async () => {
      try {
        const outcome = await onRedeemCode(normalized);
        setCodeInput("");
        if (outcome && typeof outcome === "object") {
          setLocalOutcome({
            status: outcome.status ?? "early_access",
            relayAllowed: outcome.relayAllowed ?? true,
            tier: outcome.tier !== undefined ? outcome.tier : (effective?.tier ?? null),
            hostsUsed: outcome.hostsUsed !== undefined ? outcome.hostsUsed : (effective?.hostsUsed ?? null),
            maxHosts: outcome.maxHosts !== undefined ? outcome.maxHosts : null,
            phonesUsed: outcome.phonesUsed !== undefined ? outcome.phonesUsed : (effective?.phonesUsed ?? null),
            maxPhones: outcome.maxPhones !== undefined ? outcome.maxPhones : null,
            allowProxy: outcome.allowProxy !== undefined ? outcome.allowProxy : (effective?.allowProxy ?? false),
            monthlyCapBytes: outcome.monthlyCapBytes !== undefined ? outcome.monthlyCapBytes : null,
          });
          setSuccessMessage(
            outcome.message && outcome.message.trim().length > 0
              ? outcome.message
              : webT("settings.account.earlyAccessRedeemSuccess"),
          );
        } else {
          setLocalOutcome({
            status: "early_access",
            relayAllowed: true,
            tier: effective?.tier ?? "free",
            hostsUsed: effective?.hostsUsed ?? null,
            maxHosts: effective?.maxHosts ?? null,
            phonesUsed: effective?.phonesUsed ?? null,
            maxPhones: effective?.maxPhones ?? null,
            allowProxy: effective?.allowProxy ?? false,
            monthlyCapBytes: effective?.monthlyCapBytes ?? null,
          });
          setSuccessMessage(webT("settings.account.earlyAccessRedeemSuccess"));
        }
      } catch (error) {
        const message =
          error instanceof Error && error.message.trim().length > 0
            ? error.message
            : webT("settings.account.earlyAccessRedeemErrorFallback");
        setErrorMessage(message);
      }
    })().finally(() => setSubmitting(false));
  };

  return (
    <section
      aria-label={webT("settings.account.earlyAccessTitle")}
      data-account-early-access-card=""
      style={CARD_STYLE}
    >
      <CardHeader
        title={webT("settings.account.earlyAccessTitle")}
        description={webT("settings.account.earlyAccessSubtitle")}
        action={
          <div style={BADGE_ROW}>
            <span
              data-early-access-badge={unlocked ? "early_access" : "waitlist"}
              data-early-access-tier={resolvedTier}
            >
              <StatusPill
                label={webT(tierBadgeKey(effective?.tier, unlocked))}
                tone={unlocked ? "ready" : "warn"}
                dot={true}
              />
            </span>
          </div>
        }
      />

      {unlocked ? (
        <div
          data-early-access-active-summary=""
          style={{
            display: "flex",
            flexDirection: "column",
            gap: 8,
            paddingTop: 12,
            borderTop: `1px solid ${LINE}`,
          }}
        >
          <div style={{ ...text(13, INK, 500), wordBreak: "keep-all" }}>
            {webT("settings.account.earlyAccessActiveDetail")}
          </div>
          {unlimitedBoth ? (
            <div
              data-early-access-slots=""
              style={{
                ...text(12, MUTED),
                paddingTop: 8,
                borderTop: `1px solid ${LINE}`,
                fontVariantNumeric: "tabular-nums",
                wordBreak: "keep-all",
              }}
            >
              {webT("settings.account.earlyAccessSlotsUnlimited")}
            </div>
          ) : hostsCappedUnlimitedPhones && maxHosts != null ? (
            <div
              data-early-access-slots=""
              style={{
                ...text(12, MUTED),
                paddingTop: 8,
                borderTop: `1px solid ${LINE}`,
                fontVariantNumeric: "tabular-nums",
                wordBreak: "keep-all",
              }}
            >
              {hostsUsed != null
                ? webT("settings.account.earlyAccessSlotsHostsUsageUnlimitedPhones", {
                    hostsUsed,
                    maxHosts,
                  })
                : webT("settings.account.earlyAccessSlotsHostsUnlimitedPhones", {
                    hosts: maxHosts,
                  })}
            </div>
          ) : maxHosts != null && maxPhones != null ? (
            <div
              data-early-access-slots=""
              style={{
                ...text(12, MUTED),
                paddingTop: 8,
                borderTop: `1px solid ${LINE}`,
                fontVariantNumeric: "tabular-nums",
                wordBreak: "keep-all",
              }}
            >
              {hostsUsed != null && phonesUsed != null
                ? webT("settings.account.earlyAccessSlotsUsage", {
                    hostsUsed,
                    maxHosts,
                    phonesUsed,
                    maxPhones,
                  })
                : hostsUsed != null
                  ? webT("settings.account.earlyAccessSlotsHostsUsageCappedPhones", {
                      hostsUsed,
                      maxHosts,
                      maxPhones,
                    })
                  : webT("settings.account.earlyAccessSlotsSummary", {
                      hosts: maxHosts,
                      phones: maxPhones,
                    })}
            </div>
          ) : null}
          <div
            data-early-access-quota=""
            style={{
              ...text(12, MUTED),
              paddingTop: 8,
              borderTop: `1px solid ${LINE}`,
              fontVariantNumeric: "tabular-nums",
              wordBreak: "keep-all",
            }}
          >
            {capGib != null
              ? webT("settings.account.earlyAccessRelayCapSummary", { capGib })
              : webT("settings.account.earlyAccessRelayUnlimited")}
          </div>
        </div>
      ) : null}

      {showRedeemForm ? (
        <form {...imeForm} onSubmit={(event) => void handleSubmit(event)} style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <label htmlFor="goat2-early-access-code" style={text(12, MUTED, 500)}>
            {webT(
              unlocked
                ? "settings.account.earlyAccessUpgradeCodeLabel"
                : "settings.account.earlyAccessCodeLabel",
            )}
          </label>
          <div style={FORM_ROW}>
            <input
              id="goat2-early-access-code"
              type="text"
              value={codeInput}
              onChange={(event) => {
                setCodeInput(formatEarlyAccessInputChange(event.target.value));
                if (errorMessage) setErrorMessage(null);
              }}
              placeholder={webT("settings.account.earlyAccessCodePlaceholder")}
              autoComplete="off"
              spellCheck={false}
              disabled={submitting}
              data-early-access-code-input=""
              style={CODE_INPUT_STYLE}
            />
            <button
              type="submit"
              data-early-access-redeem-button=""
              disabled={submitting || codeInput.trim().length === 0}
              style={{ ...PRIMARY_BUTTON, ...disabledStyle(submitting || codeInput.trim().length === 0) }}
            >
              {webT(
                submitting
                  ? "settings.account.earlyAccessRedeemingAction"
                  : "settings.account.earlyAccessRedeemAction",
              )}
            </button>
          </div>
        </form>
      ) : null}

      {errorMessage ? (
        <div role="alert" data-early-access-error="" style={ERROR_BOX_STYLE}>
          <HostErrorText message={errorMessage} />
        </div>
      ) : null}

      {successMessage ? (
        <div role="status" data-early-access-success="" style={SUCCESS_BOX_STYLE}>
          {successMessage}
        </div>
      ) : null}
    </section>
  );
}
