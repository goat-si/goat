// The bot's docked right panel (inspector, a worker's thread) resizes by its left edge (#4245: "the right sidebar can't be
// resized, unlike the left one"). GOAT 1's bot task pane did the same (v1 apps/web/src/components/goatBot/
// GoatBotTaskPane.tsx:69-74 @916b5ccc1b2: useResizableWidth, 320-900 px); GOAT 2 opens it at the paper board's 320 px
// (botPanelLayout.ts BOT_PANEL_WIDTH) and never lets it squeeze the chat under BOT_CHAT_MIN_WIDTH. The handle is the
// shared split divider (split/SplitDivider.tsx): pointer drag, arrow keys, Home (back to 320 px) and End, double-click or
// Enter for even halves. The width is a setting of this device (localStorage). Content sizes itself from
// --goat2-bot-panel-width.
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { useWebT } from "../i18n/index.ts";
import { SplitDivider } from "../split/SplitDivider.tsx";
import { observeResize } from "../uiHelpersEntry.ts";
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
  const [preferred, setPreferred] = useState(storedWidth);
  const [preview, setPreview] = useState<number | null>(null);
  const [room, setRoom] = useState<number | null>(null);
  // ratchet-allow react-effect-hooks -- measures the row the panel shares with the chat, so the panel never squeezes the chat under its minimum
  useEffect(() => {
    if (!resizable) return;
    const row = dock.current?.closest<HTMLElement>("[data-split-layout]") ?? dock.current?.parentElement ?? null;
    if (!row) return;
    const update = () => setRoom(row.getBoundingClientRect().width);
    update();
    return observeResize(row, update);
  }, [resizable]);
  const max = Math.max(BOT_PANEL_WIDTH, Math.min(BOT_PANEL_MAX_WIDTH, room === null ? BOT_PANEL_MAX_WIDTH : room - BOT_CHAT_MIN_WIDTH));
  const width = clamp(preview ?? preferred, max);
  const commit = (next: number) => {
    const value = clamp(next, max);
    setPreview(null);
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
      {resizable ? (
        <SplitDivider edge bare line="vertical" label={t("botHome.resizePanel")} value={width} min={BOT_PANEL_WIDTH} max={max} direction={-1} step={KEY_STEP} largeStep={KEY_STEP_LARGE}
          onPreview={setPreview} onCancel={() => setPreview(null)} onCommit={commit} onEqualize={() => commit((room ?? BOT_PANEL_WIDTH * 2) / 2)}
          data={{ "data-resize-handle": "vertical" }} />
      ) : null}
      {children}
    </div>
  );
}
