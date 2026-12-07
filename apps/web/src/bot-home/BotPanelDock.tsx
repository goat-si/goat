// The bot's docked right panel (inspector, a worker's thread) resizes by its left edge (#4245: "the right sidebar can't be
// resized, unlike the left one"). GOAT 1's bot task pane did the same (v1 apps/web/src/components/goatBot/
// GoatBotTaskPane.tsx:69-74 @916b5ccc1b2: useResizableWidth, 320-900 px); GOAT 2 opens it at the paper board's 320 px
// (botPanelLayout.ts BOT_PANEL_WIDTH) and never lets it squeeze the chat under BOT_CHAT_MIN_WIDTH. The handle follows the
// split pane's (SplitThreadLayout.tsx): pointer drag, arrow keys, Home / End, double-click or Enter back to 320 px. The
// width is a setting of this device (localStorage). Content sizes itself from --goat2-bot-panel-width.
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { observeResize } from "../v1/lib/observeResize.ts";
import { BOT_CHAT_MIN_WIDTH, BOT_PANEL_WIDTH } from "./botPanelLayout.ts";

export const BOT_PANEL_WIDTH_KEY = "goat2.botHome.panel.width";
export const BOT_PANEL_MAX_WIDTH = 900;
const KEY_STEP = 16;
const KEY_STEP_LARGE = 64;

const clamp = (width: number, max: number) => Math.round(Math.min(Math.max(BOT_PANEL_WIDTH, width), Math.max(BOT_PANEL_WIDTH, max)));

function storedWidth(): number {
  try {
    const stored = Number(localStorage.getItem(BOT_PANEL_WIDTH_KEY));
    return Number.isFinite(stored) && stored >= BOT_PANEL_WIDTH ? clamp(stored, BOT_PANEL_MAX_WIDTH) : BOT_PANEL_WIDTH;
  } catch {
    return BOT_PANEL_WIDTH;
  }
}

/**
 * `resizable` false (the panel is an overlay sheet, or shows content that sizes itself) renders the children in place
 * with no box of its own, so the panel stays mounted in one place across the docked / sheet breakpoint (App.tsx).
 */
export function BotPanelDock({ resizable, children }: { readonly resizable: boolean; readonly children: ReactNode }) {
  const t = useWebT();
  const dock = useRef<HTMLDivElement>(null);
  const drag = useRef<{ x: number; width: number; current: number; pointer: number } | null>(null);
  const [preferred, setPreferred] = useState(storedWidth);
  const [room, setRoom] = useState<number | null>(null);
  const [dragging, setDragging] = useState(false);
  // ratchet-allow react-effect-hooks -- measures the row the panel shares with the chat, so the panel never squeezes the chat under its minimum
  useEffect(() => {
    if (!resizable) return;
    const row = dock.current?.closest<HTMLElement>("[data-split-layout]") ?? dock.current?.parentElement ?? null;
    if (!row) return;
    const update = () => setRoom(row.getBoundingClientRect().width);
    update();
    return observeResize(row, update);
  }, [resizable]);
  const max = Math.min(BOT_PANEL_MAX_WIDTH, room === null ? BOT_PANEL_MAX_WIDTH : room - BOT_CHAT_MIN_WIDTH);
  const width = clamp(preferred, max);
  const commit = (next: number) => {
    const value = clamp(next, max);
    setPreferred(value);
    try {
      localStorage.setItem(BOT_PANEL_WIDTH_KEY, String(value));
    } catch {
      // Storage can be unavailable: the width then holds for this session only.
    }
  };
  const style = resizable
    ? ({ "--goat2-bot-panel-width": width + "px", display: "flex", flex: "none", minHeight: 0, minWidth: 0, position: "relative", width } as CSSProperties)
    : { display: "contents" };
  return (
    <div ref={dock} data-bot-panel-dock={resizable ? "" : undefined} style={style}>
      {resizable ? <div
        role="separator"
        aria-label={t("botHome.resizePanel")}
        aria-orientation="vertical"
        aria-valuemin={BOT_PANEL_WIDTH}
        aria-valuemax={Math.max(BOT_PANEL_WIDTH, Math.round(max))}
        aria-valuenow={width}
        tabIndex={0}
        data-resize-handle="vertical"
        data-dragging={dragging ? "true" : undefined}
        onKeyDown={(event) => {
          if (isImeComposingEvent(event)) return;
          const step = event.shiftKey ? KEY_STEP_LARGE : KEY_STEP;
          const next = event.key === "ArrowLeft" ? width + step : event.key === "ArrowRight" ? width - step : event.key === "Home" ? BOT_PANEL_WIDTH : event.key === "End" ? max : event.key === "Enter" ? BOT_PANEL_WIDTH : null;
          if (next === null) return;
          event.preventDefault();
          event.stopPropagation();
          commit(next);
        }}
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          event.currentTarget.focus();
          drag.current = { x: event.clientX, width, current: width, pointer: event.pointerId };
          setDragging(true);
          event.currentTarget.setPointerCapture(event.pointerId);
        }}
        onPointerMove={(event) => {
          if (drag.current?.pointer !== event.pointerId) return;
          drag.current.current = clamp(drag.current.width + drag.current.x - event.clientX, max);
          setPreferred(drag.current.current);
        }}
        onPointerUp={(event) => {
          if (drag.current?.pointer !== event.pointerId) return;
          const value = drag.current.current;
          drag.current = null;
          setDragging(false);
          commit(value);
        }}
        onPointerCancel={() => {
          if (drag.current) setPreferred(drag.current.width);
          drag.current = null;
          setDragging(false);
        }}
        onDoubleClick={() => commit(BOT_PANEL_WIDTH)}
        style={{ bottom: 0, cursor: "col-resize", left: -5, outline: "none", position: "absolute", top: 0, touchAction: "none", width: 10, zIndex: 2 }}
      >
        <span aria-hidden="true" data-resize-rail="" style={{ bottom: 0, left: 4.25, pointerEvents: "none", position: "absolute", top: 0, width: 1.5 }} />
      </div> : null}
      {children}
    </div>
  );
}
