// Danger Zone & Mesh Unbind Card for Settings > Account (Web/Desktop).
import type { CSSProperties } from "react";
import { useWebT } from "../i18n/index.ts";
import { INK, LINE, MUTED, text } from "../providers/ui.tsx";

function UnlinkSvg() {
  return (
    <svg width={13} height={13} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="m18.84 12.25 1.72-1.71a5 5 0 0 0-7.07-7.07l-1.72 1.71" />
      <path d="m5.17 11.75-1.71 1.71a5 5 0 0 0 7.07 7.07l1.71-1.71" />
      <line x1={2} y1={2} x2={22} y2={22} />
    </svg>
  );
}

function TrashSvg() {
  return (
    <svg width={13} height={13} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M3 6h18" />
      <path d="M8 6V4h8v2" />
      <path d="M19 6l-1 14H6L5 6" />
      <path d="M10 11v6" />
      <path d="M14 11v6" />
    </svg>
  );
}
import {
  CardHeader,
  DANGER_CARD_STYLE,
  SECONDARY_BUTTON,
  disabledStyle,
} from "./projects/styles.tsx";

const ROW_BETWEEN: CSSProperties = {
  display: "flex",
  alignItems: "center",
  justifyContent: "space-between",
  gap: 12,
  flexWrap: "wrap",
};
const DIVIDED_ROW: CSSProperties = {
  ...ROW_BETWEEN,
  paddingTop: 12,
  borderTop: `1px solid ${LINE}`,
};
const STACK_4: CSSProperties = { display: "flex", flexDirection: "column", gap: 4, minWidth: 0, flex: "1 1 260px" };
const DANGER_OUTLINE_BUTTON: CSSProperties = {
  backgroundColor: "var(--goat2-surface)",
  border: "1px solid var(--goat2-danger-border)",
  borderRadius: "var(--radius-mark)",
  cursor: "pointer",
  padding: "6px 12px",
  flexShrink: 0,
  display: "inline-flex",
  alignItems: "center",
  gap: 6,
  ...text(12, "var(--signal-danger, var(--goat2-danger))", 600),
};
const INLINE_ICON_BTN: CSSProperties = {
  ...SECONDARY_BUTTON,
  display: "inline-flex",
  alignItems: "center",
  gap: 6,
};
const ERROR_BOX: CSSProperties = {
  backgroundColor: "var(--goat2-surface-subtle)",
  border: "1px solid var(--goat2-danger-border)",
  borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
  padding: "8px 12px",
  ...text(12, "var(--signal-danger, var(--goat2-danger))"),
};

export interface AccountDangerZoneCardProps {
  readonly signedIn: boolean;
  readonly meshBound: boolean;
  readonly afterDeletionUnbindOnly?: boolean | undefined;
  readonly busyAction: "unbind" | "delete" | null;
  readonly unbindError?: string | null | undefined;
  readonly onUnbindMesh?: (() => void) | undefined;
  readonly onOpenDeleteDialog?: (() => void) | undefined;
}

export function AccountDangerZoneCard({
  signedIn,
  meshBound,
  afterDeletionUnbindOnly = false,
  busyAction,
  unbindError,
  onUnbindMesh,
  onOpenDeleteDialog,
}: AccountDangerZoneCardProps) {
  const webT = useWebT();
  const showUnbind = meshBound && onUnbindMesh !== undefined;
  const showDelete = !afterDeletionUnbindOnly && (signedIn || meshBound) && onOpenDeleteDialog !== undefined;
  if (!showUnbind && !showDelete) return null;

  const busy = busyAction !== null;

  return (
    <section
      aria-label={webT("settings.account.dangerZoneTitle")}
      data-account-danger-zone=""
      style={DANGER_CARD_STYLE}
    >
      <CardHeader
        title={webT("settings.account.dangerZoneTitle")}
        description={webT("settings.account.dangerZoneSubtitle")}
      />

      {showUnbind ? (
        <div data-account-unbind-row="" style={ROW_BETWEEN}>
          <div style={STACK_4}>
            <div style={text(13, INK, 600)}>
              {webT(
                afterDeletionUnbindOnly
                  ? "settings.account.finishUnbindTitle"
                  : "settings.account.unbindMeshTitle",
              )}
            </div>
            <p style={{ ...text(12, MUTED), margin: 0 }}>
              {webT(
                afterDeletionUnbindOnly
                  ? "settings.account.finishUnbindDetail"
                  : "settings.account.unbindMeshDetail",
              )}
            </p>
          </div>
          <button
            type="button"
            data-account-unbind-btn=""
            disabled={busy}
            onClick={onUnbindMesh}
            style={{ ...INLINE_ICON_BTN, ...disabledStyle(busy) }}
          >
            <UnlinkSvg />
            <span>
              {busyAction === "unbind"
                ? webT("settings.account.unbindingMeshAction")
                : webT(
                    afterDeletionUnbindOnly
                      ? "settings.account.finishUnbindAction"
                      : "settings.account.unbindMeshAction",
                  )}
            </span>
          </button>
        </div>
      ) : null}

      {unbindError ? (
        <div role="alert" data-account-unbind-error="" style={ERROR_BOX}>
          {unbindError}
        </div>
      ) : null}

      {showDelete ? (
        <div data-account-delete-row="" style={showUnbind ? DIVIDED_ROW : ROW_BETWEEN}>
          <div style={STACK_4}>
            <div style={text(13, INK, 600)}>{webT("settings.account.deleteAccountTitle")}</div>
            <p style={{ ...text(12, MUTED), margin: 0 }}>
              {webT("settings.account.deleteAccountCardDetail")}
            </p>
          </div>
          <button
            type="button"
            data-account-open-delete=""
            disabled={busy}
            onClick={onOpenDeleteDialog}
            style={{ ...DANGER_OUTLINE_BUTTON, ...disabledStyle(busy) }}
          >
            <TrashSvg />
            <span>{webT("settings.account.deleteAccountAction")}</span>
          </button>
        </div>
      ) : null}
    </section>
  );
}
