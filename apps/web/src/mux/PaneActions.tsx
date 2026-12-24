// The action cluster of a Space pane's header: split right, split down, zoom, the menu with the rest (swap with a
// neighbour, equalize, rename, dissolve) and close. Controls keep their place: what cannot run now dims and says why.
import { useRef, type ReactNode } from "react";
import type { MuxPaneDirection } from "@goat2/client";
import { Menu, MenuItem, MenuPopup, MenuSeparator, MenuShortcut, MenuTrigger } from "../components/ui/menu.tsx";
import { HintTooltip } from "../HintTooltip.tsx";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { CloseGlyph, MoreGlyph, SplitDownGlyph, SplitRightGlyph, ZoomGlyph } from "./muxIcons.tsx";
import { muxShortcutLabel } from "./muxShortcuts.ts";

const SWAPS: ReadonlyArray<{ readonly direction: MuxPaneDirection; readonly label: WebTranslationKey }> = [
  { direction: "left", label: "mux.pane.swapLeft" },
  { direction: "right", label: "mux.pane.swapRight" },
  { direction: "up", label: "mux.pane.swapUp" },
  { direction: "down", label: "mux.pane.swapDown" },
];

export interface PaneActionsProps {
  readonly platform: string;
  readonly kind: "chat" | "terminal";
  /** Another pane has the focus, so these controls step back. */
  readonly quiet: boolean;
  readonly zoomed: boolean;
  /** The stage fits one more pane. */
  readonly room: boolean;
  readonly onSplit: ((zone: "right" | "bottom") => void) | null;
  readonly onZoom: () => void;
  readonly canSwap: (direction: MuxPaneDirection) => boolean;
  readonly onSwap: (direction: MuxPaneDirection) => void;
  readonly onEqualize: () => void;
  readonly onRename: (() => void) | null;
  readonly onDissolve: () => void;
  readonly onClose: () => void;
}

export function PaneActions(props: PaneActionsProps) {
  const t = useWebT();
  const { platform, kind, zoomed, onSplit } = props;
  // Rename starts once the menu has closed, and the menu then keeps its focus return to itself (finalFocus): it would blur
  // the field and end the edit. The mark lasts until the menu opens again, because the return is decided after the close.
  const renameNext = useRef(false);
  const button = (action: string, label: string, glyph: ReactNode, run: () => void, enabled = true) => (
    <HintTooltip label={label} side="bottom">
      <button type="button" className="goat2-pane-btn" aria-label={label} aria-disabled={enabled ? undefined : "true"} data-mux-pane-action={action}
        onClick={(event) => { if (enabled && event.detail <= 1) run(); }}>{glyph}</button>
    </HintTooltip>
  );
  // A thread shows in one pane only, so splitting a chat opens its terminal there; Cmd+D stays the diff in a chat.
  const splitLabel = (zone: "right" | "bottom") => !props.room ? t("mux.pane.full")
    : kind === "terminal" ? t(zone === "right" ? "mux.pane.splitRight" : "mux.pane.splitDown", { shortcut: muxShortcutLabel(zone === "right" ? "splitTerminal" : "splitTerminalDown", platform) })
    : t(zone === "right" ? "mux.pane.terminalRight" : "mux.pane.terminalDown");
  const closeLabel = t("mux.pane.close", { shortcut: muxShortcutLabel("closePane", platform) });
  return (
    <span className="goat2-pane-actions" data-quiet={props.quiet ? "true" : undefined}>
      {button("split-right", splitLabel("right"), <SplitRightGlyph />, () => onSplit?.("right"), props.room && onSplit !== null)}
      {button("split-down", splitLabel("bottom"), <SplitDownGlyph />, () => onSplit?.("bottom"), props.room && onSplit !== null)}
      {button("zoom", t(zoomed ? "mux.pane.unzoom" : "mux.pane.zoom", { shortcut: muxShortcutLabel("zoom", platform) }), <ZoomGlyph zoomed={zoomed} />, props.onZoom)}
      <Menu
        onOpenChange={(open) => { if (open) renameNext.current = false; }}
        onOpenChangeComplete={(open) => { if (!open && renameNext.current) props.onRename?.(); }}
      >
        <HintTooltip label={t("mux.pane.actions")} side="bottom">
          <MenuTrigger render={<button type="button" className="goat2-pane-btn" aria-label={t("mux.pane.actions")} data-mux-pane-action="more" />}><MoreGlyph /></MenuTrigger>
        </HintTooltip>
        <MenuPopup align="end" finalFocus={() => !renameNext.current} data-mux-pane-menu="">
          {SWAPS.map(({ direction, label }) => (
            <MenuItem key={direction} disabled={!props.canSwap(direction)} data-mux-pane-swap={direction} onClick={() => props.onSwap(direction)}>
              {t(label)}<MenuShortcut>{muxShortcutLabel(`swap.${direction}`, platform)}</MenuShortcut>
            </MenuItem>
          ))}
          <MenuItem data-mux-pane-equalize="" onClick={props.onEqualize}>{t("mux.pane.equalize")}<MenuShortcut>{muxShortcutLabel("equalize", platform)}</MenuShortcut></MenuItem>
          <MenuSeparator />
          <MenuItem disabled={props.onRename === null} data-mux-pane-rename="" onClick={() => { renameNext.current = true; }}>{t("mux.pane.rename")}</MenuItem>
          <MenuItem data-mux-pane-dissolve="" onClick={props.onDissolve}>{t("mux.pane.dissolve")}<MenuShortcut>{muxShortcutLabel("dissolveSpace", platform)}</MenuShortcut></MenuItem>
        </MenuPopup>
      </Menu>
      <HintTooltip label={closeLabel} side="bottom">
        <button type="button" className="goat2-pane-btn" aria-label={closeLabel} data-mux-pane-close="" onClick={(event) => { if (event.detail <= 1) props.onClose(); }}><CloseGlyph /></button>
      </HintTooltip>
    </span>
  );
}
