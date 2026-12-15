import { useCallback, useContext, useEffect, useState } from "react";
import { Platform, Pressable, ScrollView, Text, View } from "react-native";
import { HeaderHeightContext } from "@react-navigation/elements";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { IOS_NAV_BAR_HEIGHT } from "../../lib/layoutMetrics";
import { NATIVE_LIQUID_GLASS_SUPPORTED } from "../../native/native-glass";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { useQuietThreadShells } from "../../state/entities";
import { useMobileBoard } from "./useMobileBoard";
import { MobileBoardPill } from "./MobileBoardPill";
import { MobileBoardSheet } from "./MobileBoardSheet";
import { MobileBoardAdaptiveSplit } from "./MobileBoardAdaptiveSplit";
import { MobileBoardOverview } from "./MobileBoardOverview";
import { MobileBoardAttention } from "./MobileBoardAttention";
import { MobileBoardTimeline } from "./MobileBoardTimeline";
import { MobileBoardSteer } from "./MobileBoardSteer";
import { MobileBoardRescue } from "./MobileBoardRescue";
import { boardReadOnly } from "./boardPresentation";
import { useSafeGT } from "../../i18n/safeGT";

export function MobileBoardHost({
  environmentId,
  threadId,
  canOperateThread,
  onTopAccessoryHeight,
}: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly canOperateThread: boolean;
  readonly onTopAccessoryHeight: (height: number) => void;
}) {
  const insets = useSafeAreaInsets();
  const headerHeight = useContext(HeaderHeightContext) ?? insets.top + IOS_NAV_BAR_HEIGHT;
  const glass = Platform.OS === "ios" && NATIVE_LIQUID_GLASS_SUPPORTED;
  const controller = useMobileBoard({ environmentId, threadId, enabled: true });
  const gt = useSafeGT();
  const [open, setOpen] = useState(false);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [jumpSeq, setJumpSeq] = useState<number | null>(null);
  const [jumpNonce, setJumpNonce] = useState(0);
  const shells = useQuietThreadShells(open);
  const markRead = controller.markRead;
  const shown = useCallback((seq: number) => markRead(seq), [markRead]);
  const ready = controller.state.status === "ready" || (controller.state.status === "error" && controller.state.boardKnown);
  // oxlint-disable-next-line goat/react-effect-budget -- The screen consumes this overlay inset outside the board subtree.
  useEffect(() => {
    onTopAccessoryHeight(glass && ready ? 44 : 0);
    return () => onTopAccessoryHeight(0);
  }, [glass, ready, onTopAccessoryHeight]);
  if (controller.state.status === "error" && controller.state.boardKnown) return (
    <View style={glass ? { position: "absolute", left: 0, right: 0, top: headerHeight, zIndex: 1 } : undefined}>
      <Pressable accessibilityRole="button" onPress={controller.retry} className="w-full flex-row items-center gap-2 border-b border-border bg-screen px-4" style={{ minHeight: 44 }}>
        <Text className="font-semibold text-foreground">{gt("Board")}</Text>
        <Text className="text-foreground">{gt("Try again")}</Text>
      </Pressable>
    </View>
  );
  if (controller.state.status !== "ready") return null;
  const patch = controller.state.patch;
  const key = `${environmentId}:${threadId}`;
  const overview = (
    <ScrollView>
      <MobileBoardOverview patch={patch} controller={controller} canOperate={canOperateThread} />
      <MobileBoardAttention
        patch={patch}
        onJump={(seq) => {
          setJumpSeq(seq);
          setJumpNonce((value) => value + 1);
        }}
      />
    </ScrollView>
  );
  const timeline = (
    <MobileBoardTimeline patch={patch} jumpSeq={jumpSeq} jumpNonce={jumpNonce} onShown={shown} />
  );
  return (
    <>
      <View
        style={
          glass
            ? { position: "absolute", left: 0, right: 0, top: headerHeight, zIndex: 1 }
            : undefined
        }
      >
        <MobileBoardPill summary={patch.summary} onPress={() => setOpen(true)} />
      </View>
      <MobileBoardSheet
        visible={open}
        onClose={() => {
          setJumpSeq(null);
          setOpen(false);
        }}
        onBack={() => {
          if (jumpSeq !== null) setJumpSeq(null);
          else setOpen(false);
        }}
      >
        {open ? (
          <View className="flex-1">
            <MobileBoardAdaptiveSplit
              overview={overview}
              detail={timeline}
              compact={
                <View className="flex-1">
                  {overview}
                  {timeline}
                </View>
              }
            />
            <ScrollView keyboardShouldPersistTaps="handled" style={{ maxHeight: 240 }}>
              <MobileBoardSteer
                titles={Object.fromEntries(
                  shells
                    .filter((shell) => shell.environmentId === environmentId)
                    .map((shell) => [shell.id, shell.title]),
                )}
                members={patch.members}
                controller={controller}
                disabled={boardReadOnly(patch.summary) || !canOperateThread}
                draft={drafts[key] ?? ""}
                setDraft={(draft) => setDrafts((current) => ({ ...current, [key]: draft }))}
              />
              {canOperateThread ? (
                <MobileBoardRescue
                  environmentId={environmentId}
                  members={patch.members}
                  onClose={() => setOpen(false)}
                />
              ) : null}
            </ScrollView>
          </View>
        ) : null}
      </MobileBoardSheet>
    </>
  );
}
