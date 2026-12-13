// Non-interactive DOM overlay hosting the unified <AgentCursor /> above a right-panel browser
// surface. Aligns the cursor canvas to HostedBrowserWebview's live content viewport offsets
// (supporting BrowserDeviceToolbar responsive emulation and scrolling), shares one host
// agent_cursor subscription per HostClient, applies local cursor settings (visibility, name
// label, window border, reduced motion), and dims smoothly while desktop reports human control.
import { type TargetSize, windowBorderLook } from "@goat2/agent-cursor";
import { AgentCursor } from "@goat2/agent-cursor/dom";
import { useEffect, useRef, useState } from "react";
import { useShallow } from "zustand/react/shallow";
import { useOptionalHostClient } from "../host/HostProvider";
import { useWebT } from "../i18n/index.ts";
import {
  type BrowserSurfaceContentPresentation,
  type BrowserSurfaceRect,
  useBrowserSurfaceStore,
} from "./browserSurfaceStore";
import { observeResize } from "../lib/observeResize";
import { agentCursorActionKey, useAgentCursorModelLabel } from "./agentCursorActionLabel.ts";
import { useAgentCursorSettings } from "./agentCursorSettings";
import { subscribeHostAgentCursors, useAgentCursorForTab } from "./agentCursorStore";

export interface BrowserAgentCursorOverlayProps {
  readonly threadId: string;
  readonly tabId: string | null;
  readonly runtimeTabId: string;
  /** Live desktop controller reported for this tab ("human" holds for 750ms after input idle). */
  readonly controller: "human" | "agent" | "none";
}

export interface BrowserCursorViewportBox {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

/**
 * Resolves the active webview content box relative to the overlay container.
 * Uses BrowserSurfaceContentPresentation when present (aligning with BrowserDeviceToolbar
 * offsets, responsive centering, and wrapper scroll), falling back to the measured container
 * or reported surface rect.
 */
export function resolveBrowserCursorViewportBox(input: {
  readonly content: BrowserSurfaceContentPresentation | null;
  readonly measuredSize: TargetSize;
  readonly surfaceRect: BrowserSurfaceRect | null;
}): BrowserCursorViewportBox {
  const { content, measuredSize, surfaceRect } = input;
  if (content !== null && content.width > 0 && content.height > 0) {
    return {
      x: Math.round(content.x - content.scrollLeft),
      y: Math.round(content.y - content.scrollTop),
      width: Math.max(0, Math.round(content.width)),
      height: Math.max(0, Math.round(content.height)),
    };
  }
  const fallbackSize: TargetSize =
    measuredSize.width > 0 && measuredSize.height > 0
      ? measuredSize
      : surfaceRect !== null
        ? { width: surfaceRect.width, height: surfaceRect.height }
        : { width: 0, height: 0 };
  return {
    x: 0,
    y: 0,
    width: Math.max(0, Math.round(fallbackSize.width)),
    height: Math.max(0, Math.round(fallbackSize.height)),
  };
}

export function BrowserAgentCursorOverlay(props: BrowserAgentCursorOverlayProps) {
  const { threadId, tabId, runtimeTabId, controller } = props;
  const t = useWebT();
  const client = useOptionalHostClient();
  const settings = useAgentCursorSettings(client);
  const { snapshot, activeAgentCount } = useAgentCursorForTab(threadId, tabId, runtimeTabId);
  const modelLabel = useAgentCursorModelLabel(client, threadId, snapshot?.identity.runId);
  const { surfaceRect, surfaceContent } = useBrowserSurfaceStore(
    useShallow((state) => {
      const entry = state.byTabId[runtimeTabId];
      return {
        surfaceRect: entry?.rect ?? null,
        surfaceContent: entry?.content ?? null,
      };
    }),
  );
  const overlayRef = useRef<HTMLDivElement | null>(null);
  const [measuredSize, setMeasuredSize] = useState<TargetSize>({ width: 0, height: 0 });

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

  // ratchet-allow react-effect-hooks -- acquires the shared per-HostClient agent_cursor subscription when mounted
  useEffect(() => {
    if (!client) return;
    return subscribeHostAgentCursors(client);
  }, [client]);

  if (!settings.showAgentCursor) return null;

  const viewportBox = resolveBrowserCursorViewportBox({
    content: surfaceContent,
    measuredSize,
    surfaceRect,
  });
  const size: TargetSize = { width: viewportBox.width, height: viewportBox.height };

  const showLabel = settings.nameLabel === "always" || activeAgentCount >= 2;
  const reducedMotionOverride =
    settings.reduceMotion === "on" ? true : settings.reduceMotion === "off" ? false : undefined;
  const showWindowBorder = settings.windowBorder && snapshot !== null;
  // The helper's window glow (GOAT 1 Overlay.swift:28-31, GOAT 2 native OverlayBorderStyle): 4 px at 0.9 while the
  // agent moves or clicks, 2 px at 0.45 otherwise, the waiting blue while it needs you.
  const border = snapshot ? windowBorderLook(snapshot.phase, snapshot.needsYou === true) : null;
  const actionKey = agentCursorActionKey(snapshot?.action);
  const actionLabel = actionKey ? t(actionKey) : null;

  return (
    <div
      ref={overlayRef}
      aria-hidden="true"
      data-browser-agent-cursor-layer={runtimeTabId}
      className="pointer-events-none absolute inset-0 z-40 overflow-hidden"
    >
      <div
        data-browser-agent-cursor-viewport=""
        className="pointer-events-none absolute overflow-hidden"
        style={{
          left: viewportBox.x,
          top: viewportBox.y,
          width: viewportBox.width,
          height: viewportBox.height,
        }}
      >
        {showWindowBorder && border !== null ? (
          <div
            data-agent-window-border=""
            className="pointer-events-none absolute inset-0"
            style={{
              boxShadow: `inset 0 0 0 ${border.widthPx}px ${border.color}`,
              opacity: border.opacity,
            }}
          />
        ) : null}
        <AgentCursor
          snapshot={snapshot}
          size={size}
          surface="browser"
          humanInput={controller === "human"}
          showLabel={showLabel}
          actionLabel={actionLabel}
          modelLabel={modelLabel}
          {...(reducedMotionOverride === undefined ? {} : { reducedMotion: reducedMotionOverride })}
        />
      </div>
    </div>
  );
}
