// Non-interactive DOM overlay hosting the unified <AgentCursor /> above a right-panel browser
// surface. Measures the live overlay container with observeResize (falling back to the reported
// browser surface rect), subscribes to live host agent_cursor frames, applies cursor settings,
// and dims smoothly to cursorSpec.humanInput.browser.opacity (0.18) during human control with a
// 750ms idle recovery window.
import { cursorSpec, type TargetSize } from "@goat2/agent-cursor";
import { AgentCursor } from "@goat2/agent-cursor/dom";
import { useEffect, useRef, useState } from "react";
import { useOptionalHostClient } from "../../../../host/HostProvider";
import { useBrowserSurfaceStore } from "../../../browser/browserSurfaceStore";
import { observeResize } from "../../../lib/observeResize";
import { useAgentCursorSettings } from "./agentCursorSettings";
import { applyAgentCursorFrame, useAgentCursorForTab } from "./agentCursorStore";

export interface BrowserAgentCursorOverlayProps {
  readonly threadId: string;
  readonly tabId: string | null;
  readonly runtimeTabId: string;
  /** Live desktop controller reported for this tab ("human" triggers browser dimming + 750ms recovery). */
  readonly controller: "human" | "agent" | "none";
}

export function BrowserAgentCursorOverlay(props: BrowserAgentCursorOverlayProps) {
  const { threadId, tabId, runtimeTabId, controller } = props;
  const client = useOptionalHostClient();
  const settings = useAgentCursorSettings();
  const { snapshot, activeAgentCount } = useAgentCursorForTab(threadId, tabId, runtimeTabId);
  const surfaceRect = useBrowserSurfaceStore((state) => state.byTabId[runtimeTabId]?.rect ?? null);
  const overlayRef = useRef<HTMLDivElement | null>(null);
  const [measuredSize, setMeasuredSize] = useState<TargetSize>({ width: 0, height: 0 });
  const [humanDimmed, setHumanDimmed] = useState(controller === "human");

  // ratchet-allow react-effect-hooks -- observes live browser overlay container dimensions via observeResize
  useEffect(() => {
    const node = overlayRef.current;
    if (!node || !settings.showAgentCursor) return;
    const sync = () => {
      const rect = node.getBoundingClientRect();
      const width = Math.max(0, Math.round(rect.width));
      const height = Math.max(0, Math.round(rect.height));
      setMeasuredSize((previous) =>
        previous.width === width && previous.height === height ? previous : { width, height },
      );
    };
    sync();
    return observeResize(node, sync);
  }, [settings.showAgentCursor]);

  // ratchet-allow react-effect-hooks -- subscribes to host agent_cursor frames when rendered with a HostProvider
  useEffect(() => {
    if (!client) return;
    return client.subscribeAgentCursor((event) => {
      applyAgentCursorFrame(event.threadId, event.snapshot);
    });
  }, [client]);

  // ratchet-allow react-effect-hooks -- dims cursor while controller is human and holds dim for 750ms after human input stops
  useEffect(() => {
    if (controller === "human") {
      setHumanDimmed(true);
      return;
    }
    if (!humanDimmed) return;
    const timer = setTimeout(() => {
      setHumanDimmed(false);
    }, cursorSpec.humanInput.browser.holdMs);
    return () => clearTimeout(timer);
  }, [controller, humanDimmed]);

  if (!settings.showAgentCursor) return null;

  const size: TargetSize =
    measuredSize.width > 0 && measuredSize.height > 0
      ? measuredSize
      : surfaceRect !== null
        ? { width: surfaceRect.width, height: surfaceRect.height }
        : { width: 0, height: 0 };

  const showLabel = settings.nameLabel === "always" || activeAgentCount >= 2;
  const reducedMotionOverride =
    settings.reduceMotion === "on" ? true : settings.reduceMotion === "off" ? false : undefined;

  return (
    <div
      ref={overlayRef}
      aria-hidden="true"
      data-browser-agent-cursor-layer={runtimeTabId}
      className="pointer-events-none absolute inset-0 z-40 overflow-hidden"
    >
      <AgentCursor
        snapshot={snapshot}
        size={size}
        surface="browser"
        humanInput={humanDimmed}
        showLabel={showLabel}
        {...(reducedMotionOverride === undefined ? {} : { reducedMotion: reducedMotionOverride })}
      />
    </div>
  );
}
