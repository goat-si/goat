// Thread preview beside the Live panel: what a thread is doing, and one button to open it. Opening a thread
// never ends the call; the panel stays beside the thread when there is room and collapses to the pill otherwise.
import { useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { consumeEscape } from "../ui-state/escapeStack.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { liveThreadStatusLabel } from "./LiveActivityCard.tsx";
import { readLiveVoiceThreadPreview } from "./liveVoicePanelData.ts";

export interface LiveThreadPreviewTarget {
  readonly threadId: string;
  /** Viewport y of the row that opened the preview. */
  readonly top: number;
}

export function LiveThreadPreview({
  target,
  onClose,
  onOpenThread,
}: {
  readonly target: LiveThreadPreviewTarget;
  readonly onClose: () => void;
  readonly onOpenThread: ((threadId: string) => void) | undefined;
}) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const data = client ? readLiveVoiceThreadPreview(client, target.threadId) : null;
  // Mount-once ref callback: closes on a press outside, and takes focus so Escape and Enter work at once.
  const [attach] = useState(() => (node: HTMLDivElement | null) => {
    if (!node) return;
    const onPointerDown = (event: PointerEvent) => {
      if (event.target instanceof Node && !node.contains(event.target)) onClose();
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    node.querySelector<HTMLElement>("[data-live-preview-open], button")?.focus();
    return () => document.removeEventListener("pointerdown", onPointerDown, true);
  });
  const viewport = typeof window === "undefined" ? 800 : window.innerHeight;
  const top = Math.max(56, Math.min(target.top - 12, viewport - 220));
  return (
    <div
      ref={attach}
      role="dialog"
      aria-label={data?.title ?? t("liveVoiceOrb.openThread")}
      className="goat2-live-preview"
      data-live-thread-preview={target.threadId}
      style={{ top }}
      onKeyDown={(event) => {
        if (event.key !== "Escape") return;
        consumeEscape(event);
        onClose();
      }}
    >
      {data ? (
        <>
          <div className="goat2-live-preview-title">{data.title}</div>
          <div className="goat2-live-preview-meta">{[liveThreadStatusLabel(data.status, t), data.machineName, data.branch].filter(Boolean).join(" · ")}</div>
          {data.excerpt ? <div className="goat2-live-preview-excerpt">{data.excerpt}</div> : null}
        </>
      ) : (
        <div className="goat2-live-preview-meta">{t("liveVoiceOrb.cardThreadNotFound")}</div>
      )}
      <div className="goat2-live-actions">
        <button type="button" className="goat2-live-btn" onClick={onClose}>
          {t("liveVoiceOrb.close")}
        </button>
        {data && onOpenThread ? (
          <button
            type="button"
            className="goat2-live-btn goat2-live-btn-primary"
            data-live-preview-open=""
            onClick={() => {
              onOpenThread(data.threadId);
              onClose();
            }}
          >
            {t("liveVoiceOrb.openThread")}
          </button>
        ) : null}
      </div>
    </div>
  );
}
