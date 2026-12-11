import { useLatestRef } from "../lib/useLatest";
// GOAT 2 seam (G20): Single app-root mount of GOAT 1's verbatim lifted CommandPalette (@916b5ccc1b2).
import { useEffect, useLayoutEffect } from "react";
import { CommandPalette } from "../components/CommandPalette";
import { overlayModeForCommand } from "../components/CommandPalette.logic";
import { resolveShortcutCommand } from "../keybindings";
import { subscribePanelMenuAction } from "../lib/panelMenuActions";
import { V1Boundary } from "../V1Boundary.tsx";
import { LinkPullRequestDialogHost } from "../components/pullRequest/LinkPullRequestDialog.tsx";
import { isConfirmDialogActive } from "../confirmDialog.ts";
import { getResolvedKeybindings } from "../keybindingsStore.ts";
import { installPalettePort, type PaletteHostPort } from "./palettePort.ts";
import { InCommandPalette } from "./inCommandPalette.ts";
import { PaletteSearchStatusOverlay } from "./PaletteSearchStatusOverlay.tsx";

export type V1CommandPaletteProps = PaletteHostPort;

export function V1CommandPalette(props: V1CommandPaletteProps) {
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
    openNewThread: () => latestRef.current.openNewThread(),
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

  useEffect(() => {
    // Capture-phase guard runs before lifted CommandPalette's bubble-phase window keydown listener,
    // ensuring no palette/theme/usage shortcut can open over an active ConfirmDialog.
    const onCaptureKeyDown = (event: KeyboardEvent) => {
      if (!isConfirmDialogActive()) return;
      const command = resolveShortcutCommand(event, getResolvedKeybindings(), {});
      if (
        overlayModeForCommand(command) !== null ||
        command === "appearance.cycle" ||
        command === "theme.select" ||
        command === "themeEditor.toggle" ||
        command === "usage.open"
      ) {
        event.preventDefault();
        event.stopImmediatePropagation();
      }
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
