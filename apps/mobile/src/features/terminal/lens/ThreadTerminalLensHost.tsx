import {
  FOLDABLE_PANE_KEYS,
  lensPicker,
  resolveFoldableLayout,
  terminalRenderTier,
  type FoldHinge,
} from "@goat2/client";
import { AuthTerminalOperateScope } from "@goat/contracts";
import { AsyncResult } from "effect/reactivity";
import { use, useRef, useState, type ReactNode } from "react";
import { AppState, Platform, View, type LayoutChangeEvent, type ViewInstance } from "react-native";

import * as Dialog from "../../../components/ui/Dialog";
import { useSafeGT } from "../../../i18n/safeGT";
import { scopedThreadKey } from "../../../lib/scopedEntities";
import { useNativeColumnLayoutMetrics } from "../../../native/native-layout-metrics";
import { WindowHingeContext } from "../../../native/window-hinge-context";
import { readEnvironmentScope } from "../../../state/session";
import { terminalEnvironment } from "../../../state/terminal";
import { useAtomCommand } from "../../../state/use-atom-command";
import { useKnownTerminalSessions } from "../../../state/use-terminal-session";
import { useThreadSelection } from "../../../state/use-thread-selection";
import { confirmTerminalClose } from "../terminalClose";
import { getCachedTerminalGridSize } from "../terminalUiState";
import { ThreadTerminal } from "../ThreadTerminalRouteScreen";
import { useTerminalAccess } from "../useTerminalAccess";
import { LENS_SEGMENT_ROW_HEIGHT, ThreadLensSegment, type LensPickerItem } from "./ThreadLensSegment";
import type { ThreadTerminalLens } from "./useThreadTerminalLens";

/**
 * The thread's lens host (Part 7 MUX-4). Up to 768pt the thread shows its chat or one terminal, switched by the
 * segment; at 769pt and wider an open terminal sits beside the chat, snapped to a foldable's hinge. The chat and every
 * visited terminal stay mounted under the same keys in both layouts, so switching, folding and unfolding never
 * remount a view or close a PTY: a hidden view is display: none and stops resizing its PTY.
 */
export function ThreadTerminalLensHost(props: {
  readonly lens: ThreadTerminalLens;
  readonly children: ReactNode;
}) {
  const { lens } = props;
  const gt = useSafeGT();
  const closeTerminal = useAtomCommand(terminalEnvironment.close, "terminal close");
  const restartTerminal = useAtomCommand(terminalEnvironment.restart, "terminal restart");
  const metrics = useNativeColumnLayoutMetrics();
  const windowHinge = use(WindowHingeContext);
  const containerRef = useRef<ViewInstance>(null);
  const [frame, setFrame] = useState({ x: 0, width: 0 });
  const appActive = AppState.currentState !== "background";
  if (!lens.enabled) return <>{props.children}</>;

  const { snapshot } = lens;
  const topInset = Platform.OS === "ios" ? (metrics?.safeArea.top ?? 0) : 0;
  const hinge: FoldHinge | null =
    windowHinge === null ? null : { x: windowHinge.x - frame.x, width: windowHinge.width };
  const terminalOpen = snapshot.lens === "terminal" && snapshot.activeTerminalId !== null;
  const layout = frame.width > 0 ? resolveFoldableLayout({ widthPt: frame.width, hinge, terminalOpen }) : { mode: "lens" as const };
  const twoPane = layout.mode === "two-pane";
  const chatVisible = twoPane || snapshot.lens === "chat";
  const terminalVisible = snapshot.lens === "terminal";
  const picker = lensPicker(lens.terminals, snapshot.activeTerminalId);
  const items: ReadonlyArray<LensPickerItem> = lens.terminals.map((terminal) => ({
    terminalId: terminal.terminalId,
    label: lens.labels.get(terminal.terminalId) ?? terminal.terminalId,
    ended: terminal.status === "exited" || terminal.status === "error",
  }));
  const onLayout = (event: LayoutChangeEvent) => {
    const width = event.nativeEvent.layout.width;
    containerRef.current?.measureInWindow((x) => {
      setFrame((current) => (current.x === x && current.width === width ? current : { x, width }));
    });
  };

  const longPress = (terminalId: string) => {
    const { environmentId, threadId } = lens;
    if (environmentId === null || threadId === null) return;
    const label = lens.labels.get(terminalId) ?? terminalId;
    if (!readEnvironmentScope(environmentId, AuthTerminalOperateScope)) return;
    const cwd = lens.cwds.get(terminalId) ?? null;
    const grid = getCachedTerminalGridSize({ environmentId, threadId, terminalId }) ?? { cols: 80, rows: 24 };
    Dialog.alert(label, undefined, [
      ...(cwd === null
        ? []
        : [
            {
              text: gt("Restart"),
              onPress: () => {
                void restartTerminal({
                  environmentId,
                  input: { threadId, terminalId, cwd, cols: grid.cols, rows: grid.rows },
                });
              },
            },
          ]),
      {
        text: gt("Close terminal"),
        style: "destructive" as const,
        onPress: () =>
          confirmTerminalClose({
            environmentId,
            threadId,
            terminals: [{ terminalId, label }],
            canClose: () => readEnvironmentScope(environmentId, AuthTerminalOperateScope),
            close: async (request) => AsyncResult.isSuccess(await closeTerminal(request)),
            onClosed: () => {},
          }),
      },
      { text: gt("Cancel"), style: "cancel" as const },
    ]);
  };

  return (
    <View ref={containerRef} onLayout={onLayout} style={{ flex: 1, flexDirection: twoPane ? "row" : "column" }}>
      <View
        key={FOLDABLE_PANE_KEYS.chat}
        style={
          twoPane
            ? { width: layout.chat.width }
            : { flex: 1, display: chatVisible ? "flex" : "none" }
        }
        importantForAccessibility={chatVisible ? "auto" : "no-hide-descendants"}
        accessibilityElementsHidden={!chatVisible}
      >
        {props.children}
      </View>
      <View
        key={FOLDABLE_PANE_KEYS.terminal}
        pointerEvents={terminalVisible ? "auto" : "none"}
        importantForAccessibility={terminalVisible ? "auto" : "no-hide-descendants"}
        accessibilityElementsHidden={!terminalVisible}
        style={{
          position: "absolute",
          top: topInset + LENS_SEGMENT_ROW_HEIGHT,
          bottom: 0,
          left: twoPane ? layout.terminal.x : 0,
          right: 0,
          display: terminalVisible ? "flex" : "none",
        }}
      >
        {snapshot.mounted.map((terminalId) => {
          const shown = terminalVisible && terminalId === snapshot.activeTerminalId;
          const tier = terminalRenderTier({ visible: shown, focused: !twoPane || shown, appActive });
          return (
            <View
              // One session driver per thread and terminal: a reused screen that moves to another thread never hands a
              // driver aimed at the old thread to the new one.
              key={lens.key + ":" + terminalId}
              style={{ position: "absolute", inset: 0, display: shown ? "flex" : "none" }}
            >
              <LensTerminalView
                lensKey={lens.key}
                terminalId={terminalId}
                visible={tier !== "paused"}
                onShowChat={() => lens.select("chat")}
              />
            </View>
          );
        })}
      </View>
      <View
        pointerEvents="box-none"
        style={{
          position: "absolute",
          top: topInset,
          left: twoPane && terminalVisible ? layout.terminal.x : 0,
          right: 0,
        }}
      >
        <ThreadLensSegment
          lens={snapshot.lens}
          terminalCount={lens.terminals.length}
          onSelect={lens.select}
          picker={{
            visible: picker.visible || (snapshot.lens === "terminal" && lens.canOperate),
            items,
            activeTerminalId: snapshot.activeTerminalId,
            canCreate: lens.canOperate,
            onSelect: (terminalId) => lens.showTerminal(terminalId),
            onCreate: lens.createTerminal,
            onLongPress: longPress,
          }}
        />
      </View>
    </View>
  );
}

function LensTerminalView(props: {
  readonly lensKey: string;
  readonly terminalId: string;
  readonly visible: boolean;
  readonly onShowChat: () => void;
}) {
  const selection = useThreadSelection();
  const thread = selection.selectedThread;
  const access = useTerminalAccess(thread?.environmentId ?? null);
  const knownSessions = useKnownTerminalSessions({
    environmentId: thread?.environmentId ?? null,
    threadId: thread?.id ?? null,
  });
  // The global selection must be the lens's thread; a view for another thread renders nothing until it is.
  if (!thread || scopedThreadKey(thread.environmentId, thread.id) !== props.lensKey) return null;
  return (
    <ThreadTerminal
      params={{
        environmentId: String(thread.environmentId),
        threadId: String(thread.id),
        terminalId: props.terminalId,
      }}
      routeEnvironmentId={thread.environmentId}
      selection={selection}
      thread={thread}
      terminalId={props.terminalId}
      hasExplicitTerminalId
      access={access}
      knownSessions={knownSessions}
      lens={{ visible: props.visible, onShowChat: props.onShowChat }}
    />
  );
}
