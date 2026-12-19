// Live browser mirroring overlay for streamed browser surfaces (`PreviewSessionPicture` browser
// cards and `RemoteBrowserLiveView`). Renders the unified `<AgentCursor />` with target bounding
// box highlight, drag/swipe trail, click/tap ripple, and per-run active model + action badge.
// Zero `useEffect` hooks: uses stable React 19 ref cleanup callbacks for both `observeResize` and
// `subscribeHostAgentCursors`, and maps `object-contain` letterbox rects when `fit === "contain"`.
import { type TargetSize, windowBorderLook } from "@goat2/agent-cursor";
import { AgentCursor } from "@goat2/agent-cursor/dom";
import { useState } from "react";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { observeResize } from "../lib/observeResize.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { useAgentCursorSettings } from "../browser/agentCursorSettings.ts";
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import {
  subscribeHostAgentCursors,
  useBrowserCardAgentCursor,
  useDeviceCardAgentCursor,
} from "../browser/agentCursorStore.ts";
import {
  agentCursorActionKey,
  useAgentCursorModelLabel,
} from "../browser/agentCursorActionLabel.ts";

const clientKeys = new WeakMap<HostClient, number>();
let nextClientKey = 1;
function clientInstanceKey(client: HostClient | null): number {
  if (!client) return 0;
  let id = clientKeys.get(client);
  if (id === undefined) {
    id = nextClientKey++;
    clientKeys.set(client, id);
  }
  return id;
}

export interface ContainedBox {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

/**
 * Computes the exact rendered box of an `object-contain` image inside a container so cursor points,
 * target bounding boxes, and swipe trails align pixel-accurately across letterboxed stages.
 */
export function resolveContainedImageBox(
  container: TargetSize,
  frameWidth: number,
  frameHeight: number,
): ContainedBox {
  if (container.width <= 0 || container.height <= 0) {
    return { x: 0, y: 0, width: 0, height: 0 };
  }
  if (!(frameWidth > 0 && frameHeight > 0)) {
    return { x: 0, y: 0, width: container.width, height: container.height };
  }
  const containerAspect = container.width / container.height;
  const frameAspect = frameWidth / frameHeight;
  if (Math.abs(containerAspect - frameAspect) < 1e-4) {
    return { x: 0, y: 0, width: container.width, height: container.height };
  }
  if (frameAspect > containerAspect) {
    const height = container.width / frameAspect;
    return {
      x: 0,
      y: (container.height - height) / 2,
      width: container.width,
      height,
    };
  }
  const width = container.height * frameAspect;
  return {
    x: (container.width - width) / 2,
    y: 0,
    width,
    height: container.height,
  };
}

export interface BrowserLiveMirrorCursorProps {
  /** Store key for `agentCursorStore.byThreadId` (`threadKey(id, machine)` for remote threads). */
  readonly threadId: string;
  readonly tabId: string | null;
  readonly runtimeTabId?: string | null;
  /** True while a human holds takeover control (dims cursor smoothly). */
  readonly humanInput?: boolean;
  /** Use `"contain"` on letterboxed stages (`RemoteBrowserLiveView`), `"fill"` inside `<FittedScreen>`. */
  readonly fit?: "fill" | "contain";
  readonly frameWidth?: number;
  readonly frameHeight?: number;
}

interface LiveMirrorCursorSurfaceProps {
  readonly threadId: string;
  readonly snapshot: AgentCursorSnapshot | null;
  readonly activeAgentCount: number;
  readonly humanInput: boolean;
  readonly fit: "fill" | "contain";
  readonly frameWidth: number;
  readonly frameHeight: number;
  readonly surfaceKind: "browser" | "phone";
}

function LiveMirrorCursorSurface({
  threadId,
  snapshot,
  activeAgentCount,
  humanInput,
  fit,
  frameWidth,
  frameHeight,
  surfaceKind,
}: LiveMirrorCursorSurfaceProps) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const settings = useAgentCursorSettings(client);
  const modelLabel = useAgentCursorModelLabel(client, threadId, snapshot?.identity.runId);
  const [measured, setMeasured] = useState<TargetSize>({ width: 0, height: 0 });
  const depsRef = useLatestRef({ client });

  // Stable React 19 ref cleanup callback (0 useEffect hooks, 0 subscription churn on re-renders).
  const [containerRef] = useState(() => (node: HTMLDivElement | null) => {
    if (!node) return;
    const { client: activeClient } = depsRef.current;
    const releaseSub = activeClient ? subscribeHostAgentCursors(activeClient) : null;
    const sync = () => {
      const rect = node.getBoundingClientRect();
      const width = Math.max(0, rect.width);
      const height = Math.max(0, rect.height);
      setMeasured((prev) =>
        Math.abs(prev.width - width) < 0.5 && Math.abs(prev.height - height) < 0.5
          ? prev
          : { width, height },
      );
    };
    sync();
    const stopResize = observeResize(node, sync);
    return () => {
      stopResize();
      releaseSub?.();
    };
  });

  if (!settings.showAgentCursor) return null;

  const box: ContainedBox =
    fit === "contain"
      ? resolveContainedImageBox(measured, frameWidth, frameHeight)
      : { x: 0, y: 0, width: measured.width, height: measured.height };
  const actionKey = agentCursorActionKey(snapshot?.action);
  const actionLabel = actionKey ? t(actionKey) : null;
  const showLabel = settings.nameLabel === "always" || activeAgentCount >= 2;
  const reducedMotion =
    settings.reduceMotion === "on" ? true : settings.reduceMotion === "off" ? false : undefined;
  const showWindowBorder = settings.windowBorder && snapshot !== null;
  const border = snapshot ? windowBorderLook(snapshot.phase, snapshot.needsYou === true) : null;

  const clientKey = clientInstanceKey(client);

  return (
    <div
      key={clientKey}
      ref={containerRef}
      aria-hidden="true"
      data-browser-live-mirror-cursor={surfaceKind === "browser" ? "" : undefined}
      data-phone-live-mirror-cursor={surfaceKind === "phone" ? "" : undefined}
      className="pointer-events-none absolute inset-0 z-30 overflow-hidden"
    >
      <div
        data-browser-live-mirror-viewport={surfaceKind === "browser" ? "" : undefined}
        data-phone-live-mirror-viewport={surfaceKind === "phone" ? "" : undefined}
        className="pointer-events-none absolute overflow-hidden"
        style={{
          left: box.x,
          top: box.y,
          width: box.width,
          height: box.height,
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
          size={{ width: box.width, height: box.height }}
          surface="browser"
          humanInput={humanInput}
          showLabel={showLabel}
          actionLabel={actionLabel}
          modelLabel={modelLabel}
          {...(reducedMotion === undefined ? {} : { reducedMotion })}
        />
      </div>
    </div>
  );
}

export function BrowserLiveMirrorCursor({
  threadId,
  tabId,
  runtimeTabId = null,
  humanInput = false,
  fit = "fill",
  frameWidth = 0,
  frameHeight = 0,
}: BrowserLiveMirrorCursorProps) {
  const { snapshot, activeAgentCount } = useBrowserCardAgentCursor(threadId, tabId, runtimeTabId);
  return (
    <LiveMirrorCursorSurface
      threadId={threadId}
      snapshot={snapshot}
      activeAgentCount={activeAgentCount}
      humanInput={humanInput}
      fit={fit}
      frameWidth={frameWidth}
      frameHeight={frameHeight}
      surfaceKind="browser"
    />
  );
}

export function PhoneLiveMirrorCursor({
  threadId,
  deviceId,
  humanInput = false,
  fit = "fill",
  frameWidth = 0,
  frameHeight = 0,
}: {
  readonly threadId: string;
  readonly deviceId: string | null;
  readonly humanInput?: boolean;
  readonly fit?: "fill" | "contain";
  readonly frameWidth?: number;
  readonly frameHeight?: number;
}) {
  const { snapshot, activeAgentCount } = useDeviceCardAgentCursor(threadId, deviceId);
  return (
    <LiveMirrorCursorSurface
      threadId={threadId}
      snapshot={snapshot}
      activeAgentCount={activeAgentCount}
      humanInput={humanInput}
      fit={fit}
      frameWidth={frameWidth}
      frameHeight={frameHeight}
      surfaceKind="phone"
    />
  );
}
