import { ThreadContextDragGhost } from "./chat/ThreadContextDragGhost";
import { type EnvironmentId, type KeybindingCommand } from "@goat2/contracts";
import { useLocation } from "~/npm-shims/tanstack-react-router.tsx";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { GoatBotTemplatePicker } from "./goatBot/GoatBotTemplatePicker";
import { useAtomValue } from "@effect/atom-react";
import { useTheme } from "../hooks/useTheme";
import { useLatestRef } from "../lib/useLatest";
import { isPreviewFocused } from "../lib/previewFocus";
import { isTerminalFocused } from "../lib/terminalFocus";
import { selectActiveRightPanel, useRightPanelStore } from "../rightPanelStore";
import { selectThreadTerminalUiState, useTerminalUiStateStore } from "../terminalUiStateStore";
import { openEscapeOwner } from "../ui-state/escapeStack";
import {
  type CommandPaletteReturnContext,
  overlayModeForCommand,
  type SearchOverlayMode,
} from "./CommandPalette.logic";
import { childSearchEscape, useChildSearchEscape } from "./CommandPalette.escape";
import { CommandPaletteDialogFrame } from "./CommandPaletteDialogFrame";
import { useCommandPaletteOpenRequests, usePaletteReducer } from "./useCommandPaletteOpenRequests";
import { APPEARANCE_OPTIONS, notifyThemeSaveFailure } from "../commandPaletteAppearance";
import { toggleThemeEditorForTheme } from "./settings/themeEditorStore";
import { primaryServerKeybindingsAtom } from "../state/server";
import { resolveShortcutCommand } from "../keybindings";
import { CommandDialog } from "../palette/CommandDialog";
import { toastManager } from "./ui/toast";
import { ComposerHandleContext } from "../composerHandleContext";
import type { ChatComposerHandle } from "./chat/ChatComposer";
import { useThreadRouteTarget } from "../hooks/useThreadRouteTarget";
import { deferredSurface } from "../deferredSurface";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed";
import type { OpenCommandPaletteDialogProps } from "../palette/command-palette/types";
import { webT } from "../i18n/index.ts";

// GOAT 2 entry split: the open palette's body (its groups, browse, add-project and search rows) is its own chunk. The
// popup mounts it only while the palette is open; preloadDeferredSurfaces (surfaces.ts) fetches it once the page is idle
// after the first frame, so Cmd+K finds it loaded. A chunk that did not load shows in the popup with a retry.
export const OpenCommandPaletteDialog = deferredSurface<OpenCommandPaletteDialogProps>(
  () => import("../palette/command-palette/OpenCommandPaletteDialog").then((m) => m.OpenCommandPaletteDialog),
  { failed: DeferredLoadFailedNotice },
);

export function CommandPalette({ children }: { children: ReactNode }) {
  const [templateHost, setTemplateHost] = useState<EnvironmentId | null>(null);
  const usagePageOpen = useLocation({ select: (location) => location.pathname === "/usage" });
  const [state, dispatch] = usePaletteReducer();
  const openRef = useLatestRef(state.open);
  const setOpen = (open: boolean) => dispatch({ _tag: "SetOpen", open });
  const toggleMode = (mode: SearchOverlayMode) => dispatch({ _tag: "ToggleMode", mode });
  const openAddProject = () => dispatch({ _tag: "OpenAddProject" });
  const openNewThreadIn = () => dispatch({ _tag: "OpenNewThreadIn" });
  const clearOpenIntent = () => dispatch({ _tag: "ClearOpenIntent" });
  const openChildSearch = (mode: "files" | "content", context: CommandPaletteReturnContext) =>
    dispatch({ _tag: "OpenChildSearch", mode, context });
  const keybindings = useAtomValue(primaryServerKeybindingsAtom);
  const { theme, themeHalves, resolvedTheme, appearanceMode, setAppearanceMode } = useTheme();
  const composerHandleRef = useRef<ChatComposerHandle | null>(null);
  const routeTarget = useThreadRouteTarget();
  const routeThreadRef = routeTarget?.kind === "server" ? routeTarget.threadRef : null;
  const terminalOpen = useTerminalUiStateStore((state) =>
    routeThreadRef
      ? selectThreadTerminalUiState(state.terminalUiStateByThreadKey, routeThreadRef).terminalOpen
      : false,
  );
  const previewOpen = useRightPanelStore((state) =>
    routeThreadRef
      ? selectActiveRightPanel(state.byThreadKey, routeThreadRef) === "preview"
      : false,
  );
  useChildSearchEscape(state.open, state.mode, dispatch);
  useEffect(() => {
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (!event.metaKey && !event.ctrlKey && (event.isComposing || event.keyCode === 229)) return;
      if (event.target instanceof Element && event.target.closest("[data-keybinding-capture]") !== null) return;
      const command = resolveShortcutCommand(event, keybindings, {
        context: {
          terminalFocus: isTerminalFocused(),
          terminalOpen,
          previewFocus: isPreviewFocused(),
          previewOpen,
          modelPickerOpen: composerHandleRef.current?.isModelPickerOpen() ?? false,
          usagePageOpen,
        },
      });
      const mode = overlayModeForCommand(command);
      if (
        command !== "appearance.cycle" &&
        command !== "theme.select" &&
        command !== "themeEditor.toggle" &&
        mode === null
      ) {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      if (event.repeat) return;
      if (command === "appearance.cycle") {
        const nextMode =
          appearanceMode === "system" ? "light" : appearanceMode === "light" ? "dark" : "system";
        if (!setAppearanceMode(nextMode)) {
          notifyThemeSaveFailure();
        } else {
          toastManager.add({
            id: "appearance-cycle",
            title: webT("search.palette.appearanceNow", {
              mode: webT(APPEARANCE_OPTIONS.find((option) => option.mode === nextMode)?.labelKey ?? "rail.account.themeSystem"),
            }),
            timeout: 1500,
          });
        }
        return;
      }
      if (command === "theme.select") {
        dispatch({ _tag: "OpenChangeTheme" });
        return;
      }
      if (command === "themeEditor.toggle") {
        toggleThemeEditorForTheme({ theme, themeHalves, initialAppearance: resolvedTheme });
        return;
      }
      if (mode !== null) toggleMode(mode);
    };
    window.addEventListener("keydown", onKeyDown);
    const offForwarded = window.goat2Desktop?.onMenuAction?.((action) => {
      const m = overlayModeForCommand(action as KeybindingCommand);
      if (m && (openRef.current || !openEscapeOwner())) toggleMode(m);
    });
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      offForwarded?.();
    };
  }, [
    appearanceMode,
    dispatch,
    keybindings,
    previewOpen,
    resolvedTheme,
    setAppearanceMode,
    terminalOpen,
    theme,
    themeHalves,
    toggleMode,
    usagePageOpen,
  ]);
  useCommandPaletteOpenRequests(dispatch, openAddProject, openNewThreadIn, setOpen);
  return (
    <ComposerHandleContext value={composerHandleRef}>
      <ThreadContextDragGhost />
      {templateHost && (
        <GoatBotTemplatePicker environmentId={templateHost} close={() => setTemplateHost(null)} />
      )}
      <CommandDialog
        open={state.open}
        onOpenChange={(open, eventDetails) => {
          const escape = childSearchEscape(eventDetails, open, state.mode);
          if (escape !== "ignore") {
            eventDetails.cancel();
            if (escape === "back-to-command") dispatch({ _tag: "BackToCommand" });
            return;
          }
          setOpen(open);
        }}
      >
        <div className="contents" inert={state.open}>
          {children}
        </div>
        <CommandPaletteDialogFrame mode={state.mode} setOpen={setOpen}>
          <OpenCommandPaletteDialog
            mode={state.mode}
            open={state.open}
            openIntent={state.openIntent}
            setOpen={setOpen}
            openChildSearch={openChildSearch}
            initialContext={state.restoredSearch}
            clearOpenIntent={clearOpenIntent}
            openTemplates={setTemplateHost}
          />
        </CommandPaletteDialogFrame>
      </CommandDialog>
    </ComposerHandleContext>
  );
}
