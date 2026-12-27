// In-app Keyboard Shortcuts cheatsheet dialog (Recessed Precision / Layered Neutral).
// Renders every active binding from live resolved keybindings plus built-in & desktop chords.
import { useState } from "react";
import type { ClientSettings } from "@goat2/contracts";
import { parseKeybindingShortcut } from "@goat2/client/keybinding-shortcut";
import { useWebT, type WebTranslationKey } from "./i18n/index.ts";
import { isImeComposingEvent } from "./ui-state/ime.ts";
import { KeyboardIcon, SearchIcon, SettingsIcon } from "./components/solar";
import {
  buildKeybindingRows,
  filterKeybindingRows,
  groupKeybindingRows,
  type KeybindingRow,
} from "./components/settings/KeybindingsSettings.logic";
import { KeybindingPill } from "./components/settings/KeybindingPill";
import { useKeybindingDisplayLabel } from "./components/settings/useKeybindingDisplayLabel";
import { Button } from "./components/ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "./components/ui/dialog";
import { InputGroup, InputGroupAddon, InputGroupInput } from "./components/ui/input-group";
import { formatShortcutLabel } from "./keybindings";
import { useClientSettings } from "./hooks/useSettings";
import { V1Boundary } from "./V1Boundary";
import { useResolvedKeybindings } from "./keybindingsStore.ts";
import { closeShortcutsHelp } from "./shortcutsHelpStore.ts";

export interface KeyboardShortcutsDialogProps {
  readonly open: boolean;
  readonly onOpenChange?: ((open: boolean) => void) | undefined;
  readonly onOpenSettings: () => void;
  readonly platform?: string | undefined;
}

const GROUP_TITLE_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  navigation: "shortcuts.help.group.navigation",
  files: "shortcuts.help.group.files",
  threads: "shortcuts.help.group.threads",
  composer: "shortcuts.help.group.composer",
  terminal: "shortcuts.help.group.terminal",
  preview: "shortcuts.help.group.preview",
  appearance: "shortcuts.help.group.appearance",
  scripts: "shortcuts.help.group.scripts",
  other: "shortcuts.help.group.other",
};

interface BuiltinShortcutRow {
  readonly id: string;
  readonly labelKey: WebTranslationKey;
  readonly chords: readonly string[];
}

function builtInShortcutRows(sendShortcut: ClientSettings["sendShortcut"]): ReadonlyArray<BuiltinShortcutRow> {
  const sendChords =
    sendShortcut === "mod-enter"
      ? ["mod+enter"]
      : sendShortcut === "mod-enter-multiline"
        ? ["enter", "mod+enter"]
        : ["enter"];
  return [
    { id: "builtin.stopTurn", labelKey: "shortcuts.help.builtin.stopTurn", chords: ["esc"] },
    { id: "builtin.sendPrompt", labelKey: "shortcuts.help.builtin.sendPrompt", chords: sendChords },
    { id: "builtin.newLine", labelKey: "shortcuts.help.builtin.newLine", chords: ["shift+enter"] },
    { id: "builtin.zoomIn", labelKey: "shortcuts.help.builtin.zoomIn", chords: ["mod+="] },
    { id: "builtin.zoomOut", labelKey: "shortcuts.help.builtin.zoomOut", chords: ["mod+-"] },
    { id: "builtin.resetZoom", labelKey: "shortcuts.help.builtin.resetZoom", chords: ["mod+0"] },
    // While the right panel's Browser or Artifact tab has focus the same chords zoom that tab (ui-state/panelZoom.ts).
    { id: "builtin.panelZoom", labelKey: "shortcuts.help.builtin.panelZoom", chords: ["mod+=", "mod+-", "mod+0"] },
    { id: "builtin.reload", labelKey: "shortcuts.help.builtin.reload", chords: ["mod+r"] },
    { id: "builtin.forceReload", labelKey: "shortcuts.help.builtin.forceReload", chords: ["mod+shift+r"] },
    // Split panes (split/paneChords.ts): the bot home, a thread Space and the Terminals workspace.
    { id: "builtin.splitThread", labelKey: "shortcuts.help.builtin.splitThread", chords: ["mod+alt+\\"] },
    { id: "builtin.focusPane", labelKey: "shortcuts.help.builtin.focusPane", chords: ["mod+alt+arrowleft", "mod+alt+arrowright", "mod+alt+arrowup", "mod+alt+arrowdown"] },
    { id: "builtin.swapPane", labelKey: "shortcuts.help.builtin.swapPane", chords: ["mod+alt+shift+arrowleft", "mod+alt+shift+arrowright", "mod+alt+shift+arrowup", "mod+alt+shift+arrowdown"] },
    { id: "builtin.equalizePanes", labelKey: "shortcuts.help.builtin.equalizePanes", chords: ["mod+shift+="] },
    // While the Browser panel has focus the same chord hard-reloads its page (ui-state/browserReloadShortcut.ts).
    { id: "builtin.browserHardReload", labelKey: "shortcuts.help.builtin.browserHardReload", chords: ["mod+shift+r"] },
  ];
}

function ShortcutRowView({
  row,
  label,
}: {
  readonly row: KeybindingRow;
  readonly label: string;
}) {
  return (
    <div
      data-cheatsheet-command={row.command}
      className="flex items-center justify-between gap-3 rounded-[calc(var(--radius-mark)+1px)] px-2.5 py-1.5 text-sm transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] motion-reduce:transition-none"
    >
      <div className="min-w-0 flex-1">
        <div className="truncate text-foreground">{label}</div>
        {row.when ? (
          <div className="truncate font-mono text-xs text-muted-foreground">{row.when}</div>
        ) : null}
      </div>
      <div className="shrink-0">
        <KeybindingPill shortcut={row.binding.shortcut} />
      </div>
    </div>
  );
}

function KeyboardShortcutsDialogBody({
  onClose,
  onOpenSettings,
  platform,
}: {
  readonly onClose: () => void;
  readonly onOpenSettings: () => void;
  readonly platform?: string | undefined;
}) {
  const t = useWebT();
  const labelForCommand = useKeybindingDisplayLabel();
  const keybindings = useResolvedKeybindings();
  const sendShortcut = useClientSettings((settings) => settings.sendShortcut);
  const [query, setQuery] = useState("");
  const effectivePlatform =
    platform ?? (typeof navigator !== "undefined" ? navigator.platform : "MacIntel");

  const activeRows = buildKeybindingRows(keybindings, effectivePlatform, sendShortcut).filter(
    (row) => !row.isUnassigned && row.when !== "false",
  );
  const filteredRows = filterKeybindingRows(activeRows, query, labelForCommand, effectivePlatform);
  const groups = groupKeybindingRows(filteredRows);

  const normalizedQuery = query.trim().toLowerCase();
  const builtIns = builtInShortcutRows(sendShortcut).filter((item) => {
    if (normalizedQuery.length === 0) return true;
    const label = t(item.labelKey).toLowerCase();
    if (label.includes(normalizedQuery)) return true;
    return item.chords.some((chord) => {
      if (chord.includes(normalizedQuery)) return true;
      const parsed = parseKeybindingShortcut(chord);
      return parsed !== null && formatShortcutLabel(parsed, effectivePlatform).toLowerCase().includes(normalizedQuery);
    });
  });

  const hasResults = groups.length > 0 || builtIns.length > 0;

  return (
    <DialogPopup
      data-shortcuts-cheatsheet=""
      className="max-w-2xl"
      aria-label={t("shortcuts.help.title")}
    >
          <DialogHeader>
            <DialogTitle className="flex items-center gap-2 text-base font-semibold">
              <KeyboardIcon aria-hidden className="size-4 text-muted-foreground" />
              <span>{t("shortcuts.help.title")}</span>
            </DialogTitle>
            <DialogDescription>{t("shortcuts.help.description")}</DialogDescription>
            <div className="pt-2">
              <InputGroup>
                <InputGroupAddon>
                  <SearchIcon aria-hidden className="size-3.5" />
                </InputGroupAddon>
                <InputGroupInput
                  type="text"
                  role="searchbox"
                  value={query}
                  onChange={(event) => setQuery(event.currentTarget.value)}
                  onKeyDown={(event) => {
                    if (isImeComposingEvent(event)) return;
                    if (
                      event.key === "Escape" &&
                      !event.metaKey &&
                      !event.ctrlKey &&
                      !event.altKey &&
                      !event.shiftKey &&
                      query.length > 0
                    ) {
                      event.preventDefault();
                      event.stopPropagation();
                      setQuery("");
                    }
                  }}
                  placeholder={t("shortcuts.help.searchPlaceholder")}
                  aria-label={t("shortcuts.help.searchPlaceholder")}
                  size="sm"
                />
              </InputGroup>
            </div>
          </DialogHeader>

          <DialogPanel className="max-h-[60vh] space-y-5">
            {hasResults ? (
              <>
                {groups.map((group) => {
                  const titleKey = GROUP_TITLE_KEYS[group.id] ?? "shortcuts.help.group.other";
                  return (
                    <section key={group.id} data-cheatsheet-group={group.id} className="space-y-1">
                      <h3 className="px-2.5 text-xs font-medium text-muted-foreground">
                        {t(titleKey)}
                      </h3>
                      <div className="divide-y divide-[var(--goat2-overlay-divider)] rounded-lg border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)]">
                        {group.rows.map((row) => (
                          <ShortcutRowView
                            key={row.id}
                            row={row}
                            label={labelForCommand(row.command)}
                          />
                        ))}
                      </div>
                    </section>
                  );
                })}
                {builtIns.length > 0 ? (
                  <section data-cheatsheet-group="builtin" className="space-y-1">
                    <h3 className="px-2.5 text-xs font-medium text-muted-foreground">
                      {t("shortcuts.help.group.builtin")}
                    </h3>
                    <div className="divide-y divide-[var(--goat2-overlay-divider)] rounded-lg border border-[var(--goat2-overlay-divider)] bg-[var(--surface-code-well)]">
                      {builtIns.map((item) => (
                        <div
                          key={item.id}
                          data-cheatsheet-builtin={item.id}
                          className="flex items-center justify-between gap-3 rounded-[calc(var(--radius-mark)+1px)] px-2.5 py-1.5 text-sm transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] motion-reduce:transition-none"
                        >
                          <span className="truncate text-foreground">{t(item.labelKey)}</span>
                          <span className="flex shrink-0 items-center gap-1.5">
                            {item.chords.map((chord) => {
                              const parsed = parseKeybindingShortcut(chord);
                              return parsed ? (
                                <KeybindingPill key={chord} shortcut={parsed} />
                              ) : null;
                            })}
                          </span>
                        </div>
                      ))}
                    </div>
                  </section>
                ) : null}
              </>
            ) : (
              <div className="py-10 text-center text-sm text-muted-foreground">
                {t("shortcuts.help.empty")}
              </div>
            )}
          </DialogPanel>

          <DialogFooter className="items-center justify-between sm:justify-between">
            <span className="text-xs text-muted-foreground">{t("shortcuts.help.footerHint")}</span>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-cheatsheet-customize=""
              onClick={() => {
                onClose();
                onOpenSettings();
              }}
            >
              <SettingsIcon aria-hidden className="size-3.5" />
              {t("shortcuts.help.customizeButton")}
            </Button>
          </DialogFooter>
        </DialogPopup>
  );
}

export function KeyboardShortcutsDialog({
  open,
  onOpenChange,
  onOpenSettings,
  platform,
}: KeyboardShortcutsDialogProps) {
  const handleOpenChange = (
    nextOpen: boolean,
    eventDetails?: { readonly reason?: string; readonly event?: Event; readonly cancel?: () => void },
  ) => {
    if (
      !nextOpen &&
      eventDetails?.reason === "escape-key" &&
      eventDetails.event instanceof KeyboardEvent &&
      isImeComposingEvent(eventDetails.event)
    ) {
      eventDetails.cancel?.();
      return;
    }
    if (!nextOpen) {
      closeShortcutsHelp();
    }
    onOpenChange?.(nextOpen);
  };

  return (
    <V1Boundary data-shortcuts-cheatsheet-boundary="" style={{ display: "contents" }}>
      <Dialog open={open} onOpenChange={handleOpenChange}>
        {open ? (
          <KeyboardShortcutsDialogBody
            onClose={() => handleOpenChange(false)}
            onOpenSettings={onOpenSettings}
            platform={platform}
          />
        ) : null}
      </Dialog>
    </V1Boundary>
  );
}
