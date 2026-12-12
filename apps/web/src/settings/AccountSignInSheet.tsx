// Inline browser / device-code sign-in handoff sheet used inside Settings › Account.
import { useState, type CSSProperties } from "react";
import { openExternalUrl } from "../surfaces.shell.ts";
import { useWebLocale, useWebT, type WebLocale } from "../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import { CheckIcon, CopyIcon, ExternalLinkIcon } from "../solarEntry.ts";
import {
  MONO_TEXT,
  PRIMARY_BUTTON,
  SECONDARY_BUTTON,
  SUBTLE_BOX_STYLE,
  disabledStyle,
} from "./projects/styles.tsx";

export interface AccountSignInFlow {
  readonly mode: "browser" | "device_code";
  readonly verificationUrl?: string | null;
  readonly userCode?: string | null;
  readonly expiresAt?: string | null;
  readonly message?: string | null;
  /** The code expired before sign-in finished (the account store's loginExpired, #5612). */
  readonly expired?: boolean | undefined;
  /** Who the code is for, so a new code asks the same provider (the sign-in gate does the same). */
  readonly provider?: "google" | "github" | undefined;
}

export interface AccountSignInSheetProps {
  readonly flow: AccountSignInFlow;
  readonly busy?: boolean | undefined;
  readonly error?: string | null | undefined;
  readonly onCancel?: (() => Promise<void> | void) | undefined;
  readonly onOpenExternalUrl?: ((url: string) => void) | undefined;
  /** Starts a new sign-in once the code expired (the sign-in gate's "Generate new code"). */
  readonly onRestart?: (() => void) | undefined;
  /** Replaces the Open sign-in page button's opener, so the page can learn whether the retry opened. */
  readonly onOpenSignInPage?: ((url: string) => void) | undefined;
}

const SHEET_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 12,
};

const INLINE_BUTTON_CONTENT: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  gap: 6,
};

const ACTION_ROW: CSSProperties = {
  display: "flex",
  alignItems: "center",
  gap: 8,
  flexWrap: "wrap",
};

const ROW_BETWEEN: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 12,
  flexWrap: "wrap",
};

const ALERT_BOX_STYLE: CSSProperties = {
  backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
  border: "1px solid var(--goat2-danger-border, #F2C9C9)",
  borderRadius: 8,
  padding: "8px 12px",
  ...text(12, "var(--goat2-danger, #D83A3A)"),
};

/** Copies to the system clipboard; rejects where the page has no clipboard access. */
async function writeClipboardText(code: string): Promise<void> {
  if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) {
    throw new Error("clipboard unavailable");
  }
  await navigator.clipboard.writeText(code);
}

function isLoopbackHostname(hostname: string): boolean {
  const lower = hostname.toLowerCase();
  return lower === "localhost" || lower === "127.0.0.1" || lower === "::1" || lower === "[::1]";
}

export function accountSignInFlowKey(flow: AccountSignInFlow): string {
  return `${flow.mode}|${flow.userCode ?? ""}|${flow.verificationUrl ?? ""}|${flow.expiresAt ?? ""}`;
}

export function sanitizeExternalUrl(url: string | null | undefined): string | null {
  if (!url) return null;
  const trimmed = url.trim();
  if (trimmed.length === 0) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === "https:") return parsed.toString();
    if (parsed.protocol === "http:" && isLoopbackHostname(parsed.hostname)) return parsed.toString();
    return null;
  } catch {
    return null;
  }
}

export function openSafeExternalUrl(url: string, onOpenExternalUrl?: (url: string) => void): boolean {
  const safeUrl = sanitizeExternalUrl(url);
  if (safeUrl === null) return false;
  if (onOpenExternalUrl) {
    onOpenExternalUrl(safeUrl);
    return true;
  }
  void openExternalUrl(safeUrl).catch(() => {
    if (typeof window !== "undefined") {
      window.open(safeUrl, "_blank", "noopener,noreferrer");
    }
  });
  return true;
}

export function formatExpiryDisplay(expiresAt: string, locale: WebLocale): string {
  const parsed = Date.parse(expiresAt);
  if (!Number.isFinite(parsed)) return expiresAt;
  try {
    return new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit" }).format(new Date(parsed));
  } catch {
    return expiresAt;
  }
}

export function AccountSignInSheet({
  flow,
  busy = false,
  error = null,
  onCancel,
  onOpenExternalUrl,
  onRestart,
  onOpenSignInPage,
}: AccountSignInSheetProps) {
  const webT = useWebT();
  const locale = useWebLocale();
  const flowKey = accountSignInFlowKey(flow);

  const [scopedCopied, setScopedCopied] = useState<{ readonly scope: string; readonly code: string } | null>(null);
  const [scopedCopyError, setScopedCopyError] = useState<{ readonly scope: string; readonly message: string } | null>(
    null,
  );

  const copiedCode = scopedCopied?.scope === flowKey ? scopedCopied.code : null;
  const copyError = scopedCopyError?.scope === flowKey ? scopedCopyError.message : null;
  const safeVerificationUrl = sanitizeExternalUrl(flow.verificationUrl);
  const userCode = flow.userCode?.trim() ?? "";
  const isCopied = userCode.length > 0 && copiedCode === userCode;
  // An expired code is dead: the sheet stops offering it, its copy and its sign-in page, and offers a new one.
  const expired = flow.expired === true;

  const handleCopyCode = async (code: string) => {
    setScopedCopyError(null);
    try {
      await writeClipboardText(code);
      setScopedCopied({ scope: flowKey, code });
    } catch {
      setScopedCopied(null);
      setScopedCopyError({ scope: flowKey, message: webT("settings.account.copyError") });
    }
  };

  const detailCopy = expired
    ? webT("authGate.codeExpiredHint")
    : (flow.message ??
      webT(flow.mode === "device_code" ? "settings.account.signingInDetail" : "settings.account.signingInBrowserDetail"));

  return (
    <div
      role="region"
      aria-label={webT("settings.account.signInSheetAria")}
      data-account-sign-in-sheet=""
      style={SHEET_STYLE}
    >
      <p style={{ ...text(13, MUTED), margin: 0 }}>{detailCopy}</p>

      {expired ? (
        <div role="alert" data-account-code-expired="" style={ALERT_BOX_STYLE}>
          {webT("authGate.codeExpired")}
        </div>
      ) : userCode.length > 0 ? (
        <div data-account-device-code-box="" style={SUBTLE_BOX_STYLE}>
          <div style={text(12, FAINT, 600)}>{webT("settings.account.deviceCodeLabel")}</div>
          <div style={ROW_BETWEEN}>
            <code
              data-account-device-code=""
              style={{
                ...text(18, INK, 600),
                ...MONO_TEXT,
                fontVariantNumeric: "tabular-nums",
                letterSpacing: "0.08em",
              }}
            >
              {userCode}
            </code>
            <button
              type="button"
              data-account-copy-code=""
              onClick={() => void handleCopyCode(userCode)}
              style={SECONDARY_BUTTON}
            >
              <span style={INLINE_BUTTON_CONTENT}>
                {isCopied ? <CheckIcon size={13} /> : <CopyIcon size={13} />}
                <span>
                  {isCopied ? webT("settings.account.copiedAction") : webT("settings.account.copyCodeAction")}
                </span>
              </span>
            </button>
          </div>
          {flow.expiresAt ? (
            <div style={text(12, MUTED)}>
              {webT("settings.account.codeExpires", {
                time: formatExpiryDisplay(flow.expiresAt, locale),
              })}
            </div>
          ) : null}
        </div>
      ) : flow.expiresAt ? (
        <div style={text(12, MUTED)}>
          {webT("settings.account.codeExpires", {
            time: formatExpiryDisplay(flow.expiresAt, locale),
          })}
        </div>
      ) : null}

      {copyError ? (
        <div role="alert" data-account-copy-error="" style={ALERT_BOX_STYLE}>
          {copyError}
        </div>
      ) : null}

      {error ? (
        <div role="alert" data-account-sign-in-error="" style={ALERT_BOX_STYLE}>
          {error}
        </div>
      ) : null}

      {expired ? (
        <div style={ACTION_ROW}>
          {onRestart ? (
            <button
              type="button"
              data-account-restart-sign-in=""
              disabled={busy}
              onClick={() => onRestart()}
              style={{ ...PRIMARY_BUTTON, ...disabledStyle(busy) }}
            >
              {webT("authGate.generateNewCode")}
            </button>
          ) : null}
          {onCancel ? (
            <button
              type="button"
              data-account-cancel-sign-in=""
              disabled={busy}
              onClick={() => void onCancel()}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
            >
              {webT("settings.account.cancelSignInAction")}
            </button>
          ) : null}
        </div>
      ) : safeVerificationUrl !== null || onCancel !== undefined ? (
        <div style={ACTION_ROW}>
          {safeVerificationUrl !== null ? (
            <button
              type="button"
              data-account-open-browser=""
              onClick={() =>
                onOpenSignInPage
                  ? onOpenSignInPage(safeVerificationUrl)
                  : openSafeExternalUrl(safeVerificationUrl, onOpenExternalUrl)
              }
              style={PRIMARY_BUTTON}
            >
              <span style={INLINE_BUTTON_CONTENT}>
                <ExternalLinkIcon size={13} />
                <span>{webT("settings.account.openBrowserAction")}</span>
              </span>
            </button>
          ) : null}
          {onCancel ? (
            <button
              type="button"
              data-account-cancel-sign-in=""
              disabled={busy}
              onClick={() => void onCancel()}
              style={{ ...SECONDARY_BUTTON, ...disabledStyle(busy) }}
            >
              {webT("settings.account.cancelSignInAction")}
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
