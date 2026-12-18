import { useSafeGT } from "../../i18n/safeGT";
import { Platform } from "react-native";
import { AppBar } from "../../components/ui/AppBar";
import type { AppBarAction } from "../../components/ui/AppBar.types";
import {
  MAX_TERMINAL_FONT_SIZE,
  MIN_TERMINAL_FONT_SIZE,
  TERMINAL_FONT_SIZE_STEP,
} from "../../lib/appearancePreferences";
import { basename, getTerminalStatusLabel, type TerminalMenuSession } from "./terminalMenu";

export function TerminalHeader(props: {
  readonly subtitle: string;
  readonly isEnvironmentReady: boolean;
  readonly canOperateTerminal: boolean;
  readonly browseMode?: boolean;
  readonly fontSize: number;
  readonly terminalId: string;
  readonly sessions: ReadonlyArray<TerminalMenuSession>;
  readonly status: Parameters<typeof getTerminalStatusLabel>[0];
  readonly workspaceRoot: string;
  readonly onBack: () => void;
  readonly onCloseTerminal: () => void;
  readonly onDecreaseFontSize: () => void;
  readonly onIncreaseFontSize: () => void;
  readonly onOpenNewTerminal: () => void;
  readonly onSelectTerminal: (terminalId: string) => void;
  readonly onToggleBrowseMode?: () => void;
}) {
  const gt = useSafeGT();
  const folderLabel = basename(props.workspaceRoot) ?? gt("this workspace");
  const browseMode = props.browseMode ?? false;
  const actions: Array<AppBarAction> = [];
  if (props.isEnvironmentReady && props.canOperateTerminal && props.onToggleBrowseMode) {
    actions.push({
      accessibilityLabel: browseMode ? gt("Resume typing") : gt("Browse mode"),
      icon: browseMode ? "keyboard" : "eye",
      selected: browseMode,
      onPress: props.onToggleBrowseMode,
    });
  }
  if (Platform.OS === "android" && props.isEnvironmentReady) {
    actions.push({
      accessibilityLabel: gt("Close terminal"),
      icon: "trash",
      // Tabler's trash is 18 units tall; the terminal glyph beside it is 16.
      iconScale: 16 / 18,
      destructive: true,
      disabled: !props.canOperateTerminal,
      onPress: props.onCloseTerminal,
    });
  }
  return (
    <AppBar
      title={gt("Terminal")}
      subtitle={props.subtitle}
      onBack={props.onBack}
      backInSplitView={{
        accessibilityLabel: gt("Back to chat"),
        icon: "chevron.left",
      }}
      actions={actions.length > 0 ? actions : undefined}
      menus={
        props.isEnvironmentReady
          ? [
              {
                title: gt("Terminal options"),
                icon: "terminal",
                status: getTerminalStatusLabel(props.status, gt),
                items: [
                  {
                    id: "text-size",
                    title: gt("Text size"),
                    icon: "textformat.size",
                    inline: true,
                    items: [
                      {
                        id: "font-decrease",
                        title: `A- ${Math.max(MIN_TERMINAL_FONT_SIZE, props.fontSize - TERMINAL_FONT_SIZE_STEP).toFixed(1)} pt`,
                        disabled: props.fontSize <= MIN_TERMINAL_FONT_SIZE,
                        onPress: props.onDecreaseFontSize,
                      },
                      {
                        id: "font-increase",
                        title: `A+ ${Math.min(MAX_TERMINAL_FONT_SIZE, props.fontSize + TERMINAL_FONT_SIZE_STEP).toFixed(1)} pt`,
                        disabled: props.fontSize >= MAX_TERMINAL_FONT_SIZE,
                        onPress: props.onIncreaseFontSize,
                      },
                    ],
                  },
                  ...props.sessions.map((session) => ({
                    id: `terminal-session:${session.terminalId}`,
                    title: session.displayLabel,
                    icon: "terminal",
                    subtitle: [
                      getTerminalStatusLabel(
                        {
                          status: session.status,
                          hasRunningSubprocess: session.hasRunningSubprocess,
                        },
                        gt,
                      ),
                      basename(session.cwd),
                    ]
                      .filter(Boolean)
                      .join(" · "),
                    selected: session.terminalId === props.terminalId,
                    onPress: () => props.onSelectTerminal(session.terminalId),
                  })),
                  // Android exposes Browse mode and Close as header actions (which collapse into this
                  // menu when narrow); iPhone keeps them in the options menu directly.
                  ...(Platform.OS !== "android" && props.onToggleBrowseMode
                    ? [
                        {
                          id: "terminal-browse",
                          disabled: !props.canOperateTerminal,
                          title: browseMode ? gt("Resume typing") : gt("Browse mode"),
                          icon: browseMode ? "keyboard" : "eye",
                          selected: browseMode,
                          subtitle: gt("Scroll and inspect without typing"),
                          onPress: props.onToggleBrowseMode,
                        },
                      ]
                    : []),
                  {
                    id: "terminal-new",
                    disabled: !props.canOperateTerminal,
                    title: gt("Open new terminal"),
                    icon: "plus",
                    subtitle: gt("Start another shell in {folder}", { folder: folderLabel }),
                    onPress: props.onOpenNewTerminal,
                  },
                  // Android shows Close as the trash button beside this menu; iPhone has only the menu.
                  ...(Platform.OS === "android"
                    ? []
                    : [
                        {
                          id: "terminal-close",
                          disabled: !props.canOperateTerminal,
                          destructive: true,
                          title: gt("Close terminal"),
                          icon: "xmark",
                          subtitle: gt("Stops its shell and clears its history"),
                          onPress: props.onCloseTerminal,
                        },
                      ]),
                ],
              },
            ]
          : undefined
      }
    />
  );
}
