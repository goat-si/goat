import { useWebT } from "../../../../i18n/index.ts";
// Prompt Stash UI controls (badge, collapsible banner menu, and subtle footer stash button).
// Adapted from GOAT v1 apps/web/src/components/chat/ComposerStashBadge.tsx and ComposerStashMenu.tsx
// (@916b5ccc1b2, MIT; docs/PROVENANCE.md) using the lifted v1 ComposerBanner primitives.
import { memo, useEffect, useRef, useState } from "react";
import { BookmarkIcon, FileTextIcon } from "../../../components/solar";
import { ComposerBanner } from "../../../components/chat/ComposerBanner";
import { cn } from "../../../lib/utils";
import { stashEntrySnippet, type PromptStashEntry } from "./promptStashStore.ts";
import { HintTooltip } from "../HintTooltip.tsx";

export const ComposerStashBadge = memo(function ComposerStashBadge(props: {
  readonly count: number;
  readonly menuOpen: boolean;
  readonly onToggleMenu: () => void;
}) {
  const t = useWebT();
  if (props.count === 0) return null;
  return (
    <ComposerBanner.Root
      density="comfortable"
      width="content"
      data-composer-shoulder-tab=""
      className="ml-auto"
    >
      <ComposerBanner.Row
        render={<button type="button" />}
        data-prompt-stash-badge="true"
        aria-label={t(props.menuOpen ? (props.count === 1 ? "composer.stashCloseOne" : "composer.stashCloseOther") : (props.count === 1 ? "composer.stashOpenOne" : "composer.stashOpenOther"), { count: props.count })}
        aria-expanded={props.menuOpen}
        className={cn(
          "transition-colors duration-200",
          props.menuOpen ? "text-foreground" : "text-muted-foreground hover:text-foreground",
        )}
        onPointerDown={(event) => event.preventDefault()}
        onClick={props.onToggleMenu}
      >
        <ComposerBanner.Icon>
          <BookmarkIcon />
        </ComposerBanner.Icon>
        <ComposerBanner.Content>{t("composer.stash")}</ComposerBanner.Content>
        <ComposerBanner.Actions>
          <ComposerBanner.Count className="text-muted-foreground">{props.count}</ComposerBanner.Count>
        </ComposerBanner.Actions>
      </ComposerBanner.Row>
    </ComposerBanner.Root>
  );
});

export const ComposerStashMenu = memo(function ComposerStashMenu(props: {
  readonly entries: ReadonlyArray<PromptStashEntry>;
  readonly shortcutLabel: string;
  readonly onRestore: (entry: PromptStashEntry) => void;
  readonly onDelete: (entry: PromptStashEntry) => void;
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const { entries, shortcutLabel, onRestore, onDelete, onClose } = props;
  const [highlightedId, setHighlightedId] = useState<string | null>(entries[0]?.id ?? null);
  const drawerRef = useRef<HTMLDivElement>(null);

  const highlightedEntry = entries.find((entry) => entry.id === highlightedId) ?? entries[0] ?? null;

  useEffect(() => {
    const onPointerDown = (event: PointerEvent) => {
      const drawer = drawerRef.current;
      if (
        (drawer && event.composedPath().includes(drawer)) ||
        (event.target instanceof Element && event.target.closest('[data-prompt-stash-badge="true"]'))
      ) {
        return;
      }
      onClose();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.isComposing || event.keyCode === 229) return;
      // Yield keyboard priority whenever the composer trigger popover (@/#/$//) is open.
      if (document.querySelector('[data-composer-trigger-menu="true"]')) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        onClose();
        return;
      }
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        if (entries.length === 0) return;
        event.preventDefault();
        event.stopPropagation();
        const currentIndex = entries.findIndex((entry) => entry.id === highlightedEntry?.id);
        const offset = event.key === "ArrowDown" ? 1 : -1;
        const normalizedIndex = currentIndex >= 0 ? currentIndex : offset === 1 ? -1 : 0;
        const nextIndex = (normalizedIndex + offset + entries.length) % entries.length;
        setHighlightedId(entries[nextIndex]?.id ?? null);
        return;
      }
      if (event.key === "Enter" && highlightedEntry) {
        const target = event.target;
        if (!(target instanceof Node)) return;
        // Let non-restore buttons (Delete, Close header, etc.) execute their own action on Enter.
        if (
          target instanceof Element &&
          target.closest('button:not([data-stash-restore]), [role="button"]:not([data-stash-restore])')
        ) {
          return;
        }
        const inScope =
          target === document.body ||
          drawerRef.current?.contains(target) ||
          (target instanceof Element &&
            Boolean(
              target.closest(
                '[data-prompt-stash-badge="true"], [data-chat-composer-form="true"], [data-goat2-composer-editor="true"], [role="textbox"]',
              ),
            ));
        if (inScope) {
          event.preventDefault();
          event.stopPropagation();
          onRestore(highlightedEntry);
        }
      }
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, [entries, highlightedEntry, onClose, onRestore]);

  return (
    <div ref={drawerRef} data-prompt-stash-menu="true" className="mb-1">
      <ComposerBanner.Root density="comfortable">
        <ComposerBanner.Row
          render={<button type="button" />}
          aria-expanded="true"
          onPointerDown={(event) => event.preventDefault()}
          onClick={onClose}
        >
          <ComposerBanner.Icon>
            <BookmarkIcon />
          </ComposerBanner.Icon>
          <ComposerBanner.Content className="text-muted-foreground">{t("composer.stash")}</ComposerBanner.Content>
          <ComposerBanner.Actions>
            <ComposerBanner.Count>{entries.length}</ComposerBanner.Count>
            <ComposerBanner.ToggleIcon expanded />
          </ComposerBanner.Actions>
        </ComposerBanner.Row>
        <ComposerBanner.Scroll>
          <ComposerBanner.Children render={<ul role="list" />} aria-label={t("composer.stashedPrompts")}>
            {entries.length === 0 ? (
              <ComposerBanner.Row render={<li />}>
                <ComposerBanner.Icon />
                <ComposerBanner.Content className="text-muted-foreground">
                  {t("composer.stashEmpty", { shortcut: shortcutLabel })}
                </ComposerBanner.Content>
              </ComposerBanner.Row>
            ) : (
              entries.map((entry) => (
                <ComposerBanner.Row
                  render={<li />}
                  key={entry.id}
                  data-stash-entry={entry.id}
                  data-highlighted={highlightedEntry?.id === entry.id || undefined}
                  className={cn(
                    "relative rounded-sm",
                    highlightedEntry?.id === entry.id && "bg-accent text-accent-foreground",
                  )}
                  onMouseMove={() => {
                    if (highlightedId !== entry.id) setHighlightedId(entry.id);
                  }}
                  onFocus={() => setHighlightedId(entry.id)}
                >
                  <ComposerBanner.Icon>
                    <FileTextIcon />
                  </ComposerBanner.Icon>
                  <ComposerBanner.Content>
                    <button
                      type="button"
                      className="min-w-0 flex-1 cursor-pointer truncate text-left text-foreground/85 outline-none before:absolute before:inset-0 before:rounded-sm focus-visible:before:ring-2 focus-visible:before:ring-inset focus-visible:before:ring-ring"
                      data-stash-restore={entry.id}
                      aria-label={t("composer.restoreStash", { prompt: stashEntrySnippet(entry) })}
                      onPointerDown={(event) => event.preventDefault()}
                      onClick={() => onRestore(entry)}
                    >
                      {stashEntrySnippet(entry)}
                    </button>
                  </ComposerBanner.Content>
                  <ComposerBanner.Actions>
                    {entry.largePastes.length > 0 ? (
                      <span className="shrink-0 rounded bg-muted px-1 text-[10px] text-muted-foreground">
                        {t(entry.largePastes.length === 1 ? "composer.stashPasteOne" : "composer.stashPasteOther", { count: entry.largePastes.length })}
                      </span>
                    ) : null}
                    <ComposerBanner.Dismiss
                      className="z-10"
                      aria-label={t("composer.deleteStash")}
                      onPointerDown={(event) => event.preventDefault()}
                      onClick={() => onDelete(entry)}
                    />
                  </ComposerBanner.Actions>
                </ComposerBanner.Row>
              ))
            )}
          </ComposerBanner.Children>
        </ComposerBanner.Scroll>
      </ComposerBanner.Root>
    </div>
  );
});

export const ComposerStashButton = memo(function ComposerStashButton(props: {
  readonly disabled: boolean;
  readonly shortcutLabel: string;
  readonly onStash: () => void;
}) {
  const t = useWebT();
  return (
    <HintTooltip label={t(props.disabled ? "composer.stashPromptShortcut" : "composer.stashDraftShortcut", { shortcut: props.shortcutLabel })} describe>
      <button
        type="button"
        data-composer-stash-button="true"
        disabled={props.disabled}
        aria-label={t("composer.stashDraft")}
        className={cn(
          "inline-flex size-7 shrink-0 items-center justify-center rounded-full text-muted-foreground transition-colors",
          props.disabled
            ? "cursor-default opacity-35"
            : "cursor-pointer hover:bg-accent hover:text-foreground",
        )}
        onPointerDown={(event) => event.preventDefault()}
        onClick={props.onStash}
      >
        <BookmarkIcon className="size-3.5" aria-hidden="true" />
      </button>
    </HintTooltip>
  );
});
