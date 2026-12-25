// Monochrome Point-and-Ask SnapShot attachment metadata bar (PRD Part 6, DESIGN.md tokens).
import { useState } from "react";
import type { SnapShotSource } from "@goat2/contracts";
import { useWebT } from "../../i18n/index.ts";

export const SNAP_SHOT_ATTACHMENT_FRAME_CLASS =
  "relative h-28 w-52 max-w-full overflow-hidden rounded-lg border border-border/80";

export function SnapShotAttachmentDetails(props: {
  readonly source: SnapShotSource;
  readonly onCopySnapshot?: (() => Promise<void>) | undefined;
}) {
  const t = useWebT();
  const [copied, setCopied] = useState(false);
  const { source, onCopySnapshot } = props;
  const appName = source.appName.trim();
  const windowTitle = source.windowTitle.trim();
  const showWindowTitle = windowTitle.length > 0 && windowTitle !== appName;

  const handleCopy = () => {
    if (!onCopySnapshot) return;
    void onCopySnapshot().then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    }).catch(() => undefined);
  };

  return (
    <div
      data-snapshot-attachment-details="true"
      style={{
        position: "absolute",
        insetInline: 0,
        bottom: 0,
        display: "flex",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 6,
        padding: "4px 8px",
        borderTop: "1px solid var(--border-subtle)",
        backgroundColor: "var(--surface-code-well)",
        color: "var(--fg-primary)",
        fontSize: 12,
        lineHeight: "16px",
      }}
    >
      <div style={{ minWidth: 0, flex: 1, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
        <span style={{ fontWeight: 500 }}>{appName}</span>
        {showWindowTitle ? (
          <span style={{ color: "var(--fg-muted)" }}>{` · ${windowTitle}`}</span>
        ) : null}
      </div>
      {onCopySnapshot ? (
        <button
          type="button"
          data-snapshot-copy-button="true"
          onClick={(e) => {
            e.stopPropagation();
            handleCopy();
          }}
          style={{
            backgroundColor: "var(--surface-bevel-inner)",
            border: "1px solid var(--border-bevel-inner)",
            borderRadius: "var(--radius-mark)",
            color: "var(--fg-primary)",
            cursor: "pointer",
            fontSize: 12,
            fontWeight: 500,
            padding: "1px 6px",
            flexShrink: 0,
          }}
        >
          {copied ? t("composer.snapshotCopied") : t("composer.snapshotCopy")}
        </button>
      ) : null}
    </div>
  );
}
