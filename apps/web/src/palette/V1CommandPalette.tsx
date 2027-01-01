import { useLatestRef } from "../lib/useLatest";
// GOAT 2 seam (G20): Single app-root mount of GOAT 1's verbatim lifted CommandPalette (@916b5ccc1b2).
import { useLayoutEffect } from "react";
import { CommandPalette } from "../components/CommandPalette";
import { overlayModeForCommand } from "../components/CommandPalette.logic";
import { resolveShortcutCommand } from "../keybindings";
import { subscribePanelMenuAction } from "../lib/panelMenuActions";
import { V1Boundary } from "../V1Boundary.tsx";
import { LinkPullRequestDialogHost } from "../forge/deferredLinkPullRequestDialog.tsx";
import { isConfirmDialogActive } from "../confirmDialog.ts";
import { getResolvedKeybindings } from "../keybindingsStore.ts";
import { readDomShortcutContext } from "../ui-state/shortcuts.ts";
import { useOptionalFleetFeed } from "../fleet/fleetFeedStore.ts";
import { installPalettePort, type PaletteHostPort } from "./palettePort.ts";
import { InCommandPalette } from "./inCommandPalette.ts";
import { PaletteSearchStatusOverlay } from "./PaletteSearchStatusOverlay.tsx";

export type V1CommandPaletteProps = PaletteHostPort;

export function V1CommandPalette(props: V1CommandPaletteProps) {
  useOptionalFleetFeed();
  const latestRef = useLatestRef(props);
  const { cloneProject, cancelProjectClone, createDirectory } = props;

  // Keep a stable object identity while reactive fields are unchanged,
  // and update synchronously via useLayoutEffect so consumers subscribed to usePalettePort() see the port on render 1.
  const nextSnapshot: PaletteHostPort = {
    // The latest handler when the host still offers one, else the one this snapshot was built with.
    ...(cloneProject ? { cloneProject: (input) => (latestRef.current.cloneProject ?? cloneProject)(input) } : {}),
    ...(cancelProjectClone ? { cancelProjectClone: (id) => (latestRef.current.cancelProjectClone ?? cancelProjectClone)(id) } : {}),
    // Forward exactly the arguments given (a call for this machine has no machine).
    browse: (...args) => latestRef.current.browse(...args),
    ...(createDirectory ? { createDirectory: (...args) => (latestRef.current.createDirectory ?? createDirectory)(...args) } : {}),
    openProjectFolder: (...args) => latestRef.current.openProjectFolder(...args),
    cards: () => latestRef.current.cards(),
    openThread: (threadId) => latestRef.current.openThread(threadId),
    openNewThread: (intent) => latestRef.current.openNewThread(intent),
    openBot: (botId) => latestRef.current.openBot(botId),
    ...(props.stepBot ? { stepBot: (direction) => latestRef.current.stepBot?.(direction) } : {}),
    projectsUnavailable: () => latestRef.current.projectsUnavailable(),
    searcher: props.searcher,
    connected: props.connected,
    bots: props.bots,
    cwd: props.cwd ?? null,
    activeThreadId: props.activeThreadId ?? null,
    ...(props.onToggleRightPanel ? { onToggleRightPanel: () => latestRef.current.onToggleRightPanel?.() } : {}),
    ...(props.isNewChatOpen ? { isNewChatOpen: () => latestRef.current.isNewChatOpen?.() ?? false } : {}),
  };

  useLayoutEffect(() => {
    installPalettePort(nextSnapshot);
  }, [props.connected, props.searcher, props.bots, props.cwd, props.activeThreadId, Boolean(props.cloneProject), Boolean(props.cancelProjectClone), Boolean(props.createDirectory), Boolean(props.isNewChatOpen), Boolean(props.stepBot)]);

  // Register in useLayoutEffect so the capture listener is added before child CommandPalette's useEffect bubble
  // listener; for events dispatched directly on window (at-target phase), listeners fire in registration order.
  useLayoutEffect(() => {
    // Capture-phase guard runs before lifted CommandPalette's bubble-phase window keydown listener,
    // ensuring no palette/theme/usage shortcut can open over an active ConfirmDialog or other blocking overlay.
    const onCaptureKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      // Resolve before querying the DOM so plain typing never triggers document-wide overlay scans (Perf-R4).
      const command = resolveShortcutCommand(event, getResolvedKeybindings(), {});
      const mode = overlayModeForCommand(command);
      if (
        mode === null &&
        command !== "appearance.cycle" &&
        command !== "theme.select" &&
        command !== "themeEditor.toggle" &&
        command !== "usage.open"
      ) {
        return;
      }
      const ctx = readDomShortcutContext(event, {
        confirmDialogActive: isConfirmDialogActive(),
        canStopTurn: false,
      });
      if (ctx.inKeybindingCapture || !ctx.hasOverlay) return;
      // Allow the palette's own listener to toggle/switch when it is the only open overlay.
      if (
        ctx.commandPaletteOpen === true &&
        !ctx.hasOtherOverlay &&
        !ctx.modelPickerOpen &&
        !ctx.shortcutsHelpOpen
      ) {
        return;
      }
      event.preventDefault();
      event.stopImmediatePropagation();
    };
    window.addEventListener("keydown", onCaptureKeyDown, true);

    const offPanel = subscribePanelMenuAction((action) => {
      if (action === "rightPanel.toggle") {
        latestRef.current.onToggleRightPanel?.();
      }
    });
    return () => {
      window.removeEventListener("keydown", onCaptureKeyDown, true);
      offPanel();
      installPalettePort(null);
    };
  }, []);

  return (
    <InCommandPalette value={true}>
      <V1Boundary data-command-palette-root="" style={{ display: "contents" }}>
        <CommandPalette>{null}</CommandPalette>
        <PaletteSearchStatusOverlay />
        <LinkPullRequestDialogHost />
      </V1Boundary>
    </InCommandPalette>
  );
}
