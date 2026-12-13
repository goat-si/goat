// The agent's cursor over an app's live picture in its card, drawn with the same <AgentCursor /> the browser panel draws:
// GOAT 1 PreviewSessionThumbnail.tsx:262-268,293-337 @ 916b5ccc1b2 ("drawn over its live picture like the helper draws
// it on screen, with the browser's cursor mark"). The host's point is a fraction of the window's last screenshot and the
// picture is that window at its own shape (FittedScreen), so the fraction maps onto this box, measured in fractional
// pixels as v1 does. Local cursor settings apply as in the browser overlay; v1's card never dims for a person (its
// controller is "agent" or "none").
import { AgentCursor } from "@goat2/agent-cursor/dom";
import { type TargetSize } from "@goat2/agent-cursor";
import { useEffect, useRef, useState } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { observeResize } from "../lib/observeResize";
import { agentCursorActionKey, useAgentCursorModelLabel } from "../browser/agentCursorActionLabel.ts";
import { useAgentCursorSettings } from "../browser/agentCursorSettings";
import { subscribeHostAgentCursors, useDesktopAgentCursor } from "../browser/agentCursorStore";
import {
  pairLiveFrameCursor,
  useObservedCursorTimestamp,
  type LiveDesktopFrame,
} from "./livePictureSource.ts";

export function AppPictureAgentCursor({
  threadId,
  runId,
  frame = null,
  allowUnscopedFallback = true,
}: {
  readonly threadId: string;
  readonly runId: string;
  readonly frame?: LiveDesktopFrame | null;
  readonly allowUnscopedFallback?: boolean;
}) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const settings = useAgentCursorSettings(client);
  const { snapshot: liveSnapshot, activeAgentCount } = useDesktopAgentCursor(threadId, runId);
  const cursorObservedAt = useObservedCursorTimestamp(liveSnapshot);
  const snapshot = frame
    ? pairLiveFrameCursor({
        frame,
        fallbackCursor: liveSnapshot,
        fallbackCursorAt: cursorObservedAt,
        threadId,
        runId,
        allowUnscopedFallback,
      })
    : liveSnapshot;
  const modelLabel = useAgentCursorModelLabel(client, threadId, snapshot?.identity.runId ?? (runId || null));
  const box = useRef<HTMLDivElement | null>(null);
  const [size, setSize] = useState<TargetSize>({ width: 0, height: 0 });

  // ratchet-allow react-effect-hooks -- measures the fitted app picture the cursor maps onto (v1 PreviewSessionThumbnail.tsx:306-314)
  useEffect(() => {
    const node = box.current;
    if (!node || !settings.showAgentCursor) return;
    const sync = () => {
      const rect = node.getBoundingClientRect();
      setSize((previous) =>
        previous.width === rect.width && previous.height === rect.height ? previous : { width: rect.width, height: rect.height },
      );
    };
    sync();
    return observeResize(node, sync);
  }, [settings.showAgentCursor]);

  // ratchet-allow react-effect-hooks -- acquires the shared per-HostClient agent_cursor subscription when mounted
  useEffect(() => {
    if (!client) return;
    return subscribeHostAgentCursors(client);
  }, [client]);

  if (!settings.showAgentCursor) return null;
  const reducedMotion = settings.reduceMotion === "on" ? true : settings.reduceMotion === "off" ? false : undefined;
  const actionKey = agentCursorActionKey(snapshot?.action);
  const actionLabel = actionKey ? t(actionKey) : null;
  return (
    <div ref={box} aria-hidden="true" data-app-picture-agent-cursor="" className="pointer-events-none absolute inset-0 overflow-hidden">
      <AgentCursor
        snapshot={snapshot}
        size={size}
        surface="browser"
        showLabel={settings.nameLabel === "always" || activeAgentCount >= 2}
        actionLabel={actionLabel}
        modelLabel={modelLabel}
        {...(reducedMotion === undefined ? {} : { reducedMotion })}
      />
    </div>
  );
}
