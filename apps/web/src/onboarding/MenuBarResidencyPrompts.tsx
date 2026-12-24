// Menu-bar residency UI prompts: one-time dismissible first-close notice and active-run quit dialog.
import { useId, type KeyboardEvent } from "react";
import { useWebT } from "../i18n/index.ts";
import { describedMachineKind } from "../i18n/machine.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import {
  SANS_FONT,
  compactButtonStyle,
  dangerButtonStyle,
  dockHeadingStyle,
  ghostButtonStyle,
  primaryButtonStyle,
  secondaryButtonStyle,
  subtitleStyle,
} from "./onboardingStyles.ts";
import {
  useResidencyPreferences,
  writeFirstCloseNoticeDismissed,
} from "./residencyStore.ts";

export interface FirstCloseResidencyNoticeProps {
  /** Controls whether the notice is eligible to appear (for example, right after first window close). */
  readonly visible?: boolean | undefined;
  /** Ignore persisted dismissal state (useful for explicit previews). */
  readonly ignorePersistedDismissal?: boolean | undefined;
  readonly onOpenSettings?: (() => void) | undefined;
  readonly onDismiss?: (() => void) | undefined;
}

export function FirstCloseResidencyNotice({
  visible = true,
  ignorePersistedDismissal = false,
  onOpenSettings,
  onDismiss,
}: FirstCloseResidencyNoticeProps = {}) {
  const webT = useWebT();
  const { firstCloseNoticeDismissed } = useResidencyPreferences();

  if (!visible || (!ignorePersistedDismissal && firstCloseNoticeDismissed)) {
    return null;
  }

  const handleDismiss = () => {
    writeFirstCloseNoticeDismissed(true);
    onDismiss?.();
  };

  return (
    <div
      role="status"
      aria-live="polite"
      data-residency-surface="true"
      data-residency-first-close-notice="true"
      style={{
        boxSizing: "border-box",
        width: "100%",
        maxWidth: 560,
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 12,
        paddingBlock: 10,
        paddingInline: 14,
        borderRadius: "var(--radius-control)",
        border: "1px solid var(--goat2-border-strong)",
        backgroundColor: "var(--goat2-surface)",
        color: "var(--goat2-ink)",
        fontFamily: SANS_FONT,
        boxShadow: "var(--goat2-shadow-popover)",
      }}
    >
      <p
        style={{
          margin: 0,
          fontSize: 13,
          lineHeight: "18px",
          color: "var(--goat2-ink)",
          flex: "1 1 auto",
        }}
      >
        {webT(describedMachineKind() === "mac" ? "residency.firstCloseNotice" : "residency.firstCloseNoticeTray")}
      </p>

      <div style={{ display: "flex", alignItems: "center", gap: 6, flexShrink: 0 }}>
        {onOpenSettings ? (
          <button
            type="button"
            data-onboarding-btn="secondary"
            data-residency-action="open-settings"
            onClick={onOpenSettings}
            style={{ ...secondaryButtonStyle, ...compactButtonStyle }}
          >
            {webT("residency.firstCloseSettingsAction")}
          </button>
        ) : null}

        <button
          type="button"
          data-onboarding-btn="ghost"
          data-residency-action="dismiss-notice"
          onClick={handleDismiss}
          style={{ ...ghostButtonStyle, ...compactButtonStyle }}
        >
          {webT("residency.firstCloseDismiss")}
        </button>
      </div>
    </div>
  );
}

export interface ActiveRunQuitDialogProps {
  readonly open: boolean;
  /** Strictly shown when runs are active (> 0) or unknown (null); never shown for 0. */
  readonly activeRunCount: number | null;
  readonly onKeepBackground: () => void;
  readonly onConfirmQuit: () => void;
  readonly onCancel?: (() => void) | undefined;
}

export function ActiveRunQuitDialog({
  open,
  activeRunCount,
  onKeepBackground,
  onConfirmQuit,
  onCancel,
}: ActiveRunQuitDialogProps) {
  const webT = useWebT();
  const titleId = useId();
  const bodyId = useId();

  if (!open || activeRunCount === 0) {
    return null;
  }

  const titleText =
    activeRunCount === null || !Number.isFinite(activeRunCount) || activeRunCount < 0
      ? webT("residency.quitTitleUnknown")
      : Math.floor(activeRunCount) === 1
        ? webT("residency.quitTitleOne")
        : webT("residency.quitTitleMany", { count: Math.floor(activeRunCount) });

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape" && !isImeComposingEvent(event)) {
      event.preventDefault();
      if (onCancel) {
        onCancel();
      } else {
        onKeepBackground();
      }
    }
  };

  return (
    <div
      data-residency-surface="true"
      data-residency-quit-backdrop="true"
      onKeyDown={handleKeyDown}
      style={{
        boxSizing: "border-box",
        position: "fixed",
        inset: 0,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        padding: 20,
        backgroundColor: "var(--goat2-backdrop-scrim)",
        zIndex: 50,
      }}
    >
      <div
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={bodyId}
        data-residency-quit-dialog="true"
        style={{
          boxSizing: "border-box",
          width: "100%",
          maxWidth: 400,
          backgroundColor: "var(--goat2-surface)",
          color: "var(--goat2-ink)",
          border: "1px solid var(--goat2-card-border)",
          borderRadius: "var(--radius-menu)",
          padding: 22,
          fontFamily: SANS_FONT,
          display: "flex",
          flexDirection: "column",
          gap: 16,
          boxShadow: "var(--goat2-shadow-dialog)",
        }}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <h2 id={titleId} style={dockHeadingStyle}>
            {titleText}
          </h2>
          <p id={bodyId} style={subtitleStyle}>
            {webT("residency.quitBody")}
          </p>
        </div>

        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <button
            type="button"
            data-onboarding-btn="primary"
            data-residency-action="keep-background"
            onClick={onKeepBackground}
            style={{ ...primaryButtonStyle, width: "100%" }}
          >
            {webT("residency.quitKeepBackground")}
          </button>

          <button
            type="button"
            data-onboarding-btn="danger"
            data-residency-action="confirm-quit"
            onClick={onConfirmQuit}
            style={{ ...dangerButtonStyle, width: "100%" }}
          >
            {webT("residency.quitConfirm")}
          </button>
        </div>
      </div>
    </div>
  );
}
