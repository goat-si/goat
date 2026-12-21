import { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "@goat2/client";
import { useCallback, useEffect, useState } from "react";
import { ActivityIndicator, Platform, Pressable, Text, View } from "react-native";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { useQuietThreadShells } from "../../state/entities";
import { scopedThreadKey } from "../../lib/scopedEntities";
import { useAfterSheetGone } from "../goat-bot/useAfterSheetGone";
import { useMobileBoard } from "./useMobileBoard";
import { MobileBoardSheet } from "./MobileBoardSheet";
import { MobileBoardAdaptiveSplit } from "./MobileBoardAdaptiveSplit";
import { MobileBoardOverview } from "./MobileBoardOverview";
import { MobileBoardAttention } from "./MobileBoardAttention";
import { MobileBoardTimeline } from "./MobileBoardTimeline";
import { MobileBoardSteer } from "./MobileBoardSteer";
import { MobileBoardRescue } from "./MobileBoardRescue";
import { actionableAttentionCount, boardReadOnly, mobileChannelForJump } from "./boardPresentation";
import { publishBoardEntry } from "../../lib/threadBoardEntry";
import { EMPTY_BOARD_STEER, type BoardSteerState } from "./boardSteerDraft";
import { useSafeGT } from "../../i18n/safeGT";

/**
 * The thread's Board sheet. It draws nothing over the conversation: the Thread actions menu, /board and board wake
 * rows open it through the entry this host publishes while the board is available.
 */
export function MobileBoardHost({
  environmentId,
  threadId,
  canOperateThread,
}: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly canOperateThread: boolean;
}) {
  const controller = useMobileBoard({ environmentId, threadId, enabled: true });
  const gt = useSafeGT();
  const [open, setOpen] = useState(false);
  // Steer drafts, the picked recipient and a send in flight outlive the sheet, so they live here per board.
  const [steer, setSteer] = useState<Readonly<Record<string, BoardSteerState>>>({});
  const [channels, setChannels] = useState<Record<string, string>>({});
  const [jumpSeq, setJumpSeq] = useState<number | null>(null);
  const [jumpNonce, setJumpNonce] = useState(0);
  const shells = useQuietThreadShells(open);
  const markRead = controller.markRead;
  const shown = useCallback((seq: number) => markRead(seq), [markRead]);
  const openSheet = useCallback(() => setOpen(true), []);
  const state = controller.state;
  const patch = state.status === "ready" ? state.patch : null;
  const nodeId = decodeRemoteMachineThreadId(threadId)?.nodeId;
  const remoteFailure = nodeId && state.status === "error"
    ? state.code === "remote_outdated" ? gt("Update GOAT on {machine}", { machine: nodeId })
      : state.code === "not_available" ? gt("{machine} is unavailable", { machine: nodeId }) : null
    : null;
  const available = patch !== null || (state.status === "error" && (state.boardKnown || remoteFailure !== null));
  // An open sheet rides out a reload (retry, resync) with a spinner; it closes only when the board is gone.
  if (open && !available && state.status !== "loading") setOpen(false);
  // Items whose authors left or finished never count as needing the person (boardPresentation mobileAttention).
  const needsYou = patch ? actionableAttentionCount(patch) : 0;
  const active = patch?.summary.activeCount ?? 0;
  const key = scopedThreadKey(environmentId, threadId);
  const boardId = controller.boardId;
  // Recreating a board can reuse both its thread id and member ids.
  const steerKey = JSON.stringify([key, boardId, patch?.summary.epoch]);
  const afterBoard = useAfterSheetGone(available, Platform?.OS !== "android", steerKey);
  const members = nodeId ? patch?.members.map(member => ({
    ...member, threadKey: encodeRemoteMachineThreadId(nodeId, member.threadKey),
  })) : patch?.members;
  const titles: Readonly<Record<string, string>> = Object.fromEntries(
    shells
      .filter((shell) => shell.environmentId === environmentId)
      .map((shell) => [shell.id, shell.title]),
  );
  // oxlint-disable-next-line goat/react-effect-budget -- The header menu, the composer and the feed read this entry outside the board subtree.
  useEffect(
    () => (available ? publishBoardEntry(key, { boardId, needsYou, active, open: openSheet }) : undefined),
    [available, key, boardId, needsYou, active, openSheet],
  );
  if (!available && !open) return null;
  const selectedChannel = channels[steerKey] ?? "all";
  const selectChannel = (name: string) => {
    setChannels(current => ({ ...current, [steerKey]: name }));
    setJumpSeq(null);
  };
  const jump = (seq: number) => {
    if (patch) selectChannel(mobileChannelForJump(patch, selectedChannel, seq));
    setJumpSeq(seq);
    setJumpNonce(value => value + 1);
  };
  const close = () => {
    afterBoard.cancel();
    setJumpSeq(null);
    setOpen(false);
  };
  const closeAndNavigate = (go: () => void) => {
    if (!open) return go();
    afterBoard.hold(go);
    setJumpSeq(null);
    setOpen(false);
  };
  return (
    <MobileBoardSheet
      visible={open}
      onClose={close}
      onDismiss={afterBoard.gone}
      onBack={() => {
        if (jumpSeq !== null) setJumpSeq(null);
        else close();
      }}
    >
      {!open ? null : state.status === "loading" ? (
        <View className="flex-1 items-center justify-center">
          <ActivityIndicator />
        </View>
      ) : patch === null ? (
        <View className="flex-1 items-center justify-center px-4">
          {remoteFailure ? <Text className="text-foreground">{remoteFailure}</Text> : null}
          <Pressable
            accessibilityRole="button"
            onPress={controller.retry}
            className="min-h-11 min-w-11 items-center justify-center px-4"
          >
            <Text className="text-foreground">{gt("Try again")}</Text>
          </Pressable>
        </View>
      ) : (
        <View className="flex-1">
          <MobileBoardAdaptiveSplit
            overview={
              <>
                <MobileBoardOverview selectedChannel={selectedChannel} onSelectChannel={selectChannel} onJump={jump} patch={patch} controller={controller} canOperate={canOperateThread} />
                <MobileBoardAttention
                  patch={patch}
                  members={members}
                  titles={titles}
                  canResolve={controller.canResolve && canOperateThread && !boardReadOnly(patch.summary)}
                  onResolve={controller.resolve}
                  onJump={jump}
                />
              </>
            }
            detail={
              <MobileBoardTimeline key={steerKey + selectedChannel} selectedChannel={selectedChannel} onJump={jump} patch={patch} jumpSeq={jumpSeq} jumpNonce={jumpNonce} onShown={shown} />
            }
            footer={
              <>
                <MobileBoardSteer
                  key={steerKey}
                  titles={titles}
                  members={members ?? []}
                  controller={controller}
                  disabled={boardReadOnly(patch.summary) || !canOperateThread}
                  state={steer[steerKey] ?? EMPTY_BOARD_STEER}
                  update={(change) =>
                    setSteer((current) => ({
                      ...current,
                      [steerKey]: change(current[steerKey] ?? EMPTY_BOARD_STEER),
                    }))
                  }
                />
                {canOperateThread ? (
                  <MobileBoardRescue
                    environmentId={environmentId}
                    members={members ?? []}
                    onClose={close}
                    onBeforeNavigate={closeAndNavigate}
                  />
                ) : null}
              </>
            }
          />
        </View>
      )}
    </MobileBoardSheet>
  );
}
