// Composer Dock approval & permission cards for Computer Use (no inline approval cards in chat).
// After answering, threads display only the single-line ComputerUseApprovalReceipt history row.
import type { CSSProperties } from "react";
import { webT } from "../i18n/index.ts";
import {
  useCuaCopy,
  type ComputerUseApprovalCategory,
  type ComputerUseReceiptDecision,
  type CuaLocale,
} from "./cuaCopy.ts";
import {
  AppWindowGlyph,
  BringToFrontGlyph,
  CheckReceiptGlyph,
  DenyReceiptGlyph,
  GlobeSiteGlyph,
  PauseGlyph,
  PermissionKeyGlyph,
  SensitiveActionGlyph,
} from "./cuaIcons.tsx";

export type { ComputerUseApprovalCategory, ComputerUseReceiptDecision };

export type ComputerUseApprovalDecision = "allow_once" | "always_allow" | "deny";
export type ComputerUseApprovalInputMode = "background" | "foreground_only" | "mixed";
export type ComputerUseDockPlatform = "macos" | "windows" | "linux" | "unknown";

function resolveDockPlatform(explicit?: ComputerUseDockPlatform): ComputerUseDockPlatform | undefined {
  if (explicit) return explicit;
  const desktopPlatform = typeof window !== "undefined" ? window.goat2Desktop?.platform : undefined;
  if (desktopPlatform === "darwin") return "macos";
  if (desktopPlatform === "win32") return "windows";
  if (desktopPlatform === "linux") return "linux";
  return undefined;
}

export interface ComputerUseApprovalRequestView {
  readonly requestId: string;
  readonly category: ComputerUseApprovalCategory;
  readonly botName: string;
  readonly target: string;
  /** Optional verb phrase for sensitive_action (e.g. "send this message", "complete purchase", "delete file"). */
  readonly actionLabel?: string | null;
  /** Optional secondary detail line from the request reason/prompt. */
  readonly detail?: string | null;
  /** Whether "Always allow" is offered (defaults to true for app/site/bring_to_front, false for sensitive_action). */
  readonly allowAlways?: boolean;
  /** Input mode reported by the host; foreground_only/mixed never promises background cursor-free execution. */
  readonly inputMode?: ComputerUseApprovalInputMode | null;
  /** Total queued approvals including this one. */
  readonly pendingCount?: number;
}

export interface ComputerUseApprovalDockProps {
  readonly request: ComputerUseApprovalRequestView;
  readonly disabled?: boolean;
  readonly responding?: boolean;
  readonly onDecision: (requestId: string, decision: ComputerUseApprovalDecision) => void;
  readonly platform?: ComputerUseDockPlatform;
  readonly locale?: CuaLocale;
}

const CARD_ROW_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  gap: 10,
  width: "100%",
  minWidth: 0,
};

const PRIMARY_BUTTON_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  height: 30,
  padding: "0 12px",
  borderRadius: "var(--radius-control)",
  border: "1px solid var(--goat2-ink, #0D0D0D)",
  backgroundColor: "var(--goat2-ink, #0D0D0D)",
  color: "var(--goat2-primary-ink, #FFFFFF)",
  fontSize: 12,
  fontWeight: 500,
  lineHeight: "16px",
  cursor: "pointer",
  whiteSpace: "nowrap",
};

const SECONDARY_BUTTON_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  height: 30,
  padding: "0 12px",
  borderRadius: "var(--radius-control)",
  border: "1px solid var(--control-border)",
  backgroundColor: "var(--surface-row-hover)",
  color: "var(--goat2-ink, #0D0D0D)",
  fontSize: 12,
  fontWeight: 500,
  lineHeight: "16px",
  cursor: "pointer",
  whiteSpace: "nowrap",
};

const ICON_BADGE_STYLE: CSSProperties = {
  display: "inline-flex",
  alignItems: "center",
  justifyContent: "center",
  width: 28,
  height: 28,
  borderRadius: "calc(var(--radius-control) - 2px)",
  backgroundColor: "var(--surface-row-hover)",
  border: "1px solid transparent",
  color: "var(--goat2-ink, #0D0D0D)",
  flexShrink: 0,
};

function CategoryGlyph({ category }: { readonly category: ComputerUseApprovalCategory }) {
  switch (category) {
    case "app":
      return <AppWindowGlyph size={14} />;
    case "site":
      return <GlobeSiteGlyph size={14} />;
    case "sensitive_action":
      return <SensitiveActionGlyph size={14} />;
    case "bring_to_front":
      return <BringToFrontGlyph size={14} />;
  }
}

export function ComputerUseApprovalDock({
  request,
  disabled = false,
  responding = false,
  onDecision,
  platform,
  locale,
}: ComputerUseApprovalDockProps) {
  const copy = useCuaCopy(locale);
  const resolvedPlatform = resolveDockPlatform(platform);
  const botName = request.botName.trim().length > 0 ? request.botName.trim() : "GOAT";
  const target = request.target.trim().length > 0 ? request.target.trim() : webT("cua.target.desktop", undefined, copy.locale);
  const isDisabled = disabled || responding;
  const showAlwaysAllow =
    request.allowAlways !== undefined
      ? request.allowAlways
      : request.category !== "sensitive_action";

  const headline = copy.approvalDock.headline({
    category: request.category,
    botName,
    target,
    ...(request.actionLabel !== undefined ? { actionLabel: request.actionLabel } : {}),
  });

  const isForegroundSession =
    request.inputMode === "foreground_only" ||
    request.inputMode === "mixed" ||
    (request.category === "app" &&
      request.inputMode !== "background" &&
      (resolvedPlatform === "windows" || resolvedPlatform === "linux"));

  const subcopy =
    request.category === "bring_to_front"
      ? copy.approvalDock.bringToFrontSubcopy
      : request.category === "sensitive_action"
        ? copy.approvalDock.sensitiveSubcopy
        : isForegroundSession
          ? copy.approvalDock.foregroundSubcopy
          : copy.approvalDock.screenSubcopy;

  const extraCount =
    typeof request.pendingCount === "number" && request.pendingCount > 1
      ? request.pendingCount - 1
      : 0;

  return (
    <div
      data-cua-approval-dock=""
      data-cua-approval-category={request.category}
      data-cua-request-id={request.requestId}
      style={CARD_ROW_STYLE}
    >
      <div style={{ display: "flex", alignItems: "flex-start", gap: 10, minWidth: 0 }}>
        <span style={ICON_BADGE_STYLE}>
          <CategoryGlyph category={request.category} />
        </span>
        <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0, flex: "1 1 0%" }}>
          <div
            data-cua-approval-headline=""
            style={{
              fontSize: 13,
              fontWeight: 600,
              lineHeight: "18px",
              color: "var(--goat2-ink, #0D0D0D)",
            }}
          >
            {headline}
          </div>
          <div
            data-cua-approval-subcopy=""
            style={{
              fontSize: 12,
              fontWeight: 400,
              lineHeight: "17px",
              color: "var(--goat2-muted, #5D5D5D)",
            }}
          >
            {subcopy}
          </div>
          {request.detail && request.detail.trim().length > 0 ? (
            <div
              data-cua-approval-detail=""
              style={{
                fontSize: 12,
                lineHeight: "17px",
                color: "var(--goat2-muted, #5D5D5D)",
              }}
            >
              {request.detail.trim()}
            </div>
          ) : null}
        </div>
      </div>

      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 10,
          flexWrap: "wrap",
          paddingTop: 2,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
          <button
            type="button"
            data-cua-action="allow_once"
            disabled={isDisabled}
            onClick={() => onDecision(request.requestId, "allow_once")}
            style={{
              ...PRIMARY_BUTTON_STYLE,
              opacity: isDisabled ? 0.55 : 1,
              cursor: isDisabled ? "default" : "pointer",
            }}
          >
            {copy.approvalDock.allowOnce}
          </button>
          {showAlwaysAllow ? (
            <button
              type="button"
              data-cua-action="always_allow"
              disabled={isDisabled}
              onClick={() => onDecision(request.requestId, "always_allow")}
              style={{
                ...SECONDARY_BUTTON_STYLE,
                opacity: isDisabled ? 0.55 : 1,
                cursor: isDisabled ? "default" : "pointer",
              }}
            >
              {copy.approvalDock.alwaysAllow}
            </button>
          ) : null}
          <button
            type="button"
            data-cua-action="deny"
            disabled={isDisabled}
            onClick={() => onDecision(request.requestId, "deny")}
            style={{
              ...SECONDARY_BUTTON_STYLE,
              opacity: isDisabled ? 0.55 : 1,
              cursor: isDisabled ? "default" : "pointer",
            }}
          >
            {copy.approvalDock.deny}
          </button>
        </div>

        <div
          data-cua-approval-meta=""
          style={{
            display: "inline-flex",
            alignItems: "center",
            gap: 6,
            fontSize: 12,
            lineHeight: "16px",
            color: "var(--goat2-faint, #8F8F8F)",
          }}
        >
          <span>{copy.approvalDock.requestedBy(botName)}</span>
          {extraCount > 0 ? (
            <span
              data-cua-approval-pending-count=""
              style={{
                padding: "1px 6px",
                borderRadius: 999,
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                color: "var(--goat2-muted, #5D5D5D)",
                fontVariantNumeric: "tabular-nums",
              }}
            >
              {copy.approvalDock.morePending(extraCount)}
            </span>
          ) : null}
        </div>
      </div>
    </div>
  );
}

export interface ComputerUseApprovalReceiptProps {
  readonly decision: ComputerUseReceiptDecision;
  readonly botName: string;
  readonly target: string;
  readonly timestampLabel?: string | null;
  readonly locale?: CuaLocale;
  readonly className?: string;
}

/** Single concise thread history line shown after answering a dock approval (never an inline card). */
export function ComputerUseApprovalReceipt({
  decision,
  botName,
  target,
  timestampLabel,
  locale,
  className,
}: ComputerUseApprovalReceiptProps) {
  const copy = useCuaCopy(locale);
  const resolvedBot = botName.trim().length > 0 ? botName.trim() : "GOAT";
  const resolvedTarget = target.trim().length > 0 ? target.trim() : webT("cua.target.desktop", undefined, copy.locale);
  const approved = decision === "allowed_once" || decision === "always_allowed";

  return (
    <div
      data-cua-approval-receipt=""
      data-cua-receipt-decision={decision}
      className={className}
      style={{
        display: "flex",
        alignItems: "center",
        gap: 8,
        minWidth: 0,
        padding: "4px 0",
        fontSize: 12,
        lineHeight: "17px",
        color: "var(--goat2-muted, #5D5D5D)",
      }}
    >
      <span
        style={{
          display: "inline-flex",
          alignItems: "center",
          color: approved ? "var(--goat2-status-ready, #1F9D55)" : "var(--goat2-muted, #5D5D5D)",
        }}
      >
        {approved ? <CheckReceiptGlyph size={12} /> : <DenyReceiptGlyph size={12} />}
      </span>
      <span
        style={{
          color: "var(--goat2-ink, #0D0D0D)",
          fontWeight: 500,
          overflow: "hidden",
          textOverflow: "ellipsis",
          whiteSpace: "nowrap",
        }}
      >
        {copy.approvalDock.receiptLine({ decision, botName: resolvedBot, target: resolvedTarget })}
      </span>
      {timestampLabel ? (
        <span
          style={{
            color: "var(--goat2-faint, #8F8F8F)",
            fontSize: 12,
            fontVariantNumeric: "tabular-nums",
            flexShrink: 0,
          }}
        >
          {timestampLabel}
        </span>
      ) : null}
    </div>
  );
}

export interface ComputerUsePermissionRequestView {
  readonly requestId: string;
  readonly missingPermissions?: string | null;
  readonly helperUnreachable?: boolean;
  readonly detail?: string | null;
}

export interface ComputerUsePermissionDockProps {
  readonly request: ComputerUsePermissionRequestView;
  readonly disabled?: boolean;
  readonly responding?: boolean;
  readonly onOpenSettings: () => void;
  readonly onNotNow: (requestId: string) => void;
  readonly onCheckAgain?: () => void;
  readonly platform?: ComputerUseDockPlatform;
  readonly locale?: CuaLocale;
}

/**
 * Composer Dock prompt for needs_human ("Permission needed") or "Helper did not answer".
 * Never renders as a hard error; offers "Open settings" and "Not now".
 */
export function ComputerUsePermissionDock({
  request,
  disabled = false,
  responding = false,
  onOpenSettings,
  onNotNow,
  onCheckAgain,
  platform,
  locale,
}: ComputerUsePermissionDockProps) {
  const copy = useCuaCopy(locale);
  const resolvedPlatform = resolveDockPlatform(platform);
  const isDisabled = disabled || responding;
  const unreachable = request.helperUnreachable === true;

  const headline = unreachable
    ? copy.permissionDock.helperUnreachableHeadline
    : copy.permissionDock.headline;
  const summary = unreachable
    ? copy.permissionDock.helperUnreachableSummaryForPlatform(resolvedPlatform)
    : copy.permissionDock.summary(request.missingPermissions, resolvedPlatform);

  return (
    <div
      role="status"
      data-cua-permission-dock=""
      data-cua-permission-mode={unreachable ? "helper_unreachable" : "permission_needed"}
      data-cua-request-id={request.requestId}
      style={CARD_ROW_STYLE}
    >
      <div style={{ display: "flex", alignItems: "flex-start", gap: 10, minWidth: 0 }}>
        <span style={ICON_BADGE_STYLE}>
          <PermissionKeyGlyph size={14} />
        </span>
        <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0, flex: "1 1 0%" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
            <span
              aria-hidden="true"
              style={{
                width: 6,
                height: 6,
                borderRadius: 999,
                backgroundColor: "var(--goat2-status-warn, #C27A0E)",
                flexShrink: 0,
              }}
            />
            <span
              data-cua-permission-headline=""
              style={{
                fontSize: 13,
                fontWeight: 600,
                lineHeight: "18px",
                color: "var(--goat2-ink, #0D0D0D)",
              }}
            >
              {headline}
            </span>
          </div>
          <div
            data-cua-permission-summary=""
            style={{
              fontSize: 12,
              lineHeight: "17px",
              color: "var(--goat2-muted, #5D5D5D)",
            }}
          >
            {summary}
          </div>
          {request.detail && request.detail.trim().length > 0 ? (
            <div
              style={{
                fontSize: 12,
                lineHeight: "17px",
                color: "var(--goat2-faint, #8F8F8F)",
              }}
            >
              {request.detail.trim()}
            </div>
          ) : null}
        </div>
      </div>

      <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
        {unreachable && onCheckAgain ? (
          <button
            type="button"
            data-cua-permission-action="check_again"
            disabled={isDisabled}
            onClick={onCheckAgain}
            style={{
              ...PRIMARY_BUTTON_STYLE,
              opacity: isDisabled ? 0.55 : 1,
              cursor: isDisabled ? "default" : "pointer",
            }}
          >
            {copy.permissionDock.checkAgain}
          </button>
        ) : (
          <button
            type="button"
            data-cua-permission-action="open_settings"
            disabled={isDisabled}
            onClick={onOpenSettings}
            style={{
              ...PRIMARY_BUTTON_STYLE,
              opacity: isDisabled ? 0.55 : 1,
              cursor: isDisabled ? "default" : "pointer",
            }}
          >
            {copy.permissionDock.openSettings}
          </button>
        )}
        <button
          type="button"
          data-cua-permission-action="not_now"
          disabled={isDisabled}
          onClick={() => onNotNow(request.requestId)}
          style={{
            ...SECONDARY_BUTTON_STYLE,
            opacity: isDisabled ? 0.55 : 1,
            cursor: isDisabled ? "default" : "pointer",
          }}
        >
          {copy.permissionDock.notNow}
        </button>
      </div>
    </div>
  );
}

export interface ComputerUseResumeRequestView {
  readonly requestId: string;
  readonly summary?: string | null;
  readonly detail?: string | null;
}

export interface ComputerUseResumeDockProps {
  readonly request: ComputerUseResumeRequestView;
  readonly disabled?: boolean;
  readonly responding?: boolean;
  readonly onResume: (requestId: string) => void;
  readonly onKeepPaused: (requestId: string) => void;
  readonly locale?: CuaLocale;
}

/**
 * Composer Dock card for the human-input pause prompt ("Paused, you used the screen").
 * Offers explicit Resume (accept) and Keep paused (decline) controls.
 */
export function ComputerUseResumeDock({
  request,
  disabled = false,
  responding = false,
  onResume,
  onKeepPaused,
  locale,
}: ComputerUseResumeDockProps) {
  const copy = useCuaCopy(locale);
  const isDisabled = disabled || responding;
  const detailText =
    request.detail && request.detail.trim().length > 0
      ? request.detail.trim()
      : copy.resumeDock.summary;

  return (
    <div
      role="status"
      data-cua-resume-dock=""
      data-cua-request-id={request.requestId}
      style={CARD_ROW_STYLE}
    >
      <div style={{ display: "flex", alignItems: "flex-start", gap: 10, minWidth: 0 }}>
        <span style={ICON_BADGE_STYLE}>
          <PauseGlyph size={14} />
        </span>
        <div style={{ display: "flex", flexDirection: "column", gap: 3, minWidth: 0, flex: "1 1 0%" }}>
          <span
            data-cua-resume-headline=""
            style={{
              fontSize: 13,
              fontWeight: 600,
              lineHeight: "18px",
              color: "var(--goat2-ink, #0D0D0D)",
            }}
          >
            {copy.resumeDock.headline}
          </span>
          <div
            data-cua-resume-summary=""
            style={{
              fontSize: 12,
              lineHeight: "17px",
              color: "var(--goat2-muted, #5D5D5D)",
            }}
          >
            {detailText}
          </div>
        </div>
      </div>

      <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
        <button
          type="button"
          data-cua-resume-action="resume"
          disabled={isDisabled}
          onClick={() => onResume(request.requestId)}
          style={{
            ...PRIMARY_BUTTON_STYLE,
            opacity: isDisabled ? 0.55 : 1,
            cursor: isDisabled ? "default" : "pointer",
          }}
        >
          {copy.resumeDock.resume}
        </button>
        <button
          type="button"
          data-cua-resume-action="keep_paused"
          disabled={isDisabled}
          onClick={() => onKeepPaused(request.requestId)}
          style={{
            ...SECONDARY_BUTTON_STYLE,
            opacity: isDisabled ? 0.55 : 1,
            cursor: isDisabled ? "default" : "pointer",
          }}
        >
          {copy.resumeDock.keepPaused}
        </button>
      </div>
    </div>
  );
}
