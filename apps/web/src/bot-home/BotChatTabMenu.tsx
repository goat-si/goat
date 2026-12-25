// The menu of one bot chat tab (#6571): rename, a colour, export, close. Its own chunk, loaded with the first right click.
import "../i18n/groups/botChatTools.ts";
import { useState } from "react";
import { Menu, MenuGroup, MenuGroupLabel, MenuItem, MenuPopup, MenuRadioGroup, MenuRadioItem, MenuSeparator, MenuShortcut } from "../components/ui/menu";
import { useWebT } from "../i18n/index.ts";
import { BOT_TAB_COLORS, type BotTabColor } from "./botChatTabColors.ts";

/** The tab a menu is open for, and where it was asked for. */
export interface BotTabMenuTarget {
  readonly threadId: string;
  readonly primary: boolean;
  readonly x: number;
  readonly y: number;
}

export interface BotChatTabMenuProps {
  readonly target: BotTabMenuTarget | null;
  readonly color: BotTabColor | null;
  readonly labels: { readonly rename: string; readonly close: string };
  readonly onRename: (threadId: string) => void;
  readonly onColor: (threadId: string, color: BotTabColor | null) => void;
  readonly onExport: (threadId: string) => void;
  readonly onClose: (threadId: string) => void;
  readonly onDismiss: () => void;
}

const SWATCH = "size-7 min-h-0 justify-center p-0 sm:min-h-0 data-checked:bg-transparent data-checked:ring-1 data-checked:ring-inset data-checked:ring-foreground/70 [&>span]:flex [&>span]:flex-none";

function tabElement(threadId: string): HTMLElement | null {
  return [...document.querySelectorAll<HTMLElement>("[data-bot-chat-tab]")].find((tab) => tab.dataset.botChatTab === threadId) ?? null;
}

export function BotChatTabMenu({ target, color, labels, onRename, onColor, onExport, onClose, onDismiss }: BotChatTabMenuProps) {
  const t = useWebT();
  // The last tab asked for stays while the menu fades out.
  const [shown, setShown] = useState(target);
  if (target !== null && target !== shown) setShown(target);
  // Rename and export put the focus in their own field, so the tab does not take it back.
  const [focusMoved, setFocusMoved] = useState(false);
  if (target !== null && focusMoved) setFocusMoved(false);
  if (shown === null) return null;
  const { threadId, primary, x, y } = shown;
  return (
    <Menu open={target !== null} onOpenChange={(open) => { if (!open) onDismiss(); }}>
      <MenuPopup
        align="start"
        width="content"
        anchor={{ getBoundingClientRect: () => new DOMRect(x, y, 0, 0) }}
        aria-label={t("botChatTools.tabMenu")}
        data-bot-tab-menu=""
        finalFocus={() => (focusMoved ? false : tabElement(threadId))}
      >
        <MenuItem data-tab-action="rename" onClick={() => { setFocusMoved(true); onDismiss(); onRename(threadId); }}>
          {labels.rename}
          <MenuShortcut>F2</MenuShortcut>
        </MenuItem>
        <MenuSeparator />
        <MenuGroup>
          <MenuGroupLabel>{t("botChatTools.tabColor")} · {color ? t(`app.botChatTabs.color.${color}`) : t("botChatTools.noColor")}</MenuGroupLabel>
        </MenuGroup>
        <MenuRadioGroup
          className="grid grid-cols-9 gap-0.5 px-1 pb-1"
          aria-label={t("botChatTools.tabColor")}
          value={color ?? "none"}
          onValueChange={(next: BotTabColor | "none") => onColor(threadId, next === "none" ? null : next)}
        >
          {BOT_TAB_COLORS.map((name) => (
            <MenuRadioItem key={name} value={name} closeOnClick data-tab-color={name} aria-label={t(`app.botChatTabs.color.${name}`)} className={SWATCH}>
              <span className="bct-mark" data-size="swatch" data-color={name} />
            </MenuRadioItem>
          ))}
          <MenuRadioItem value="none" closeOnClick data-tab-color="none" aria-label={t("botChatTools.noColor")} className={SWATCH}>
            <svg className="size-4 text-(--fg-muted)" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true"><circle cx="8" cy="8" r="5.5" /><path d="M4.2 11.8l7.6-7.6" /></svg>
          </MenuRadioItem>
        </MenuRadioGroup>
        <MenuSeparator />
        <MenuItem data-tab-action="export" onClick={() => { setFocusMoved(true); onExport(threadId); }}>{t("botChatTools.exportChat")}</MenuItem>
        {primary ? null : <MenuItem data-tab-action="close" onClick={() => onClose(threadId)}>{labels.close}</MenuItem>}
      </MenuPopup>
    </Menu>
  );
}
