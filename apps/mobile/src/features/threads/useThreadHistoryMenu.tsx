import { useAtomValue } from "@effect/atom-react";
import { createComputerUseHistoryCommand } from "@goat2/client-runtime/state/computer-use-history";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { useCallback, useState } from "react";
import { Platform, View } from "react-native";
import { AdaptiveOverlayFrame, AdaptiveSheetContainer } from "../../components/ui/AdaptiveSheetContainer";
import { AndroidAnchoredMenu } from "../../components/ui/AndroidAnchoredMenu";
import { Button } from "../../components/ui/Button";
import { Menu } from "../../components/ui/Menu";
import { IconButton } from "../../components/ui/IconButton";
import { AppText } from "../../components/ui/AppText";
import { connectionAtomRuntime } from "../../connection/runtime";
import { ThreadComputerUseHistory } from "./ThreadComputerUseHistory";

const command = createComputerUseHistoryCommand(connectionAtomRuntime);

export function useThreadHistoryMenu(environmentId: EnvironmentId, threadId: ThreadId) {
  const canRead = useAtomValue(command.permissionAtom(environmentId));
  const [opened, setOpened] = useState<string | null>(null);
  const identity = `${environmentId}:${threadId}`;
  const select = useCallback(
    (id: string) => {
      if (id === "input-history" && canRead) setOpened(identity);
    },
    [canRead, identity],
  );
  const close = () => setOpened(null);
  return {
    actions: canRead
      ? [{ id: "input-history", title: "Computer use history", image: "clock" }]
      : [],
    select,
    dialog:
      opened === identity && canRead ? (
        <AdaptiveSheetContainer layout="window" visible transparent animationType="fade" onRequestClose={close}>
          <View className="flex-1 bg-backdrop">
            <AdaptiveOverlayFrame className="items-center justify-center px-6">
            <View className="w-full max-w-md gap-4 rounded-3xl bg-screen p-6">
              <AppText accessibilityRole="header" className="text-xl font-goat-semibold">
                Input history
              </AppText>
              <ThreadComputerUseHistory environmentId={environmentId} threadId={threadId} />
              <Button label="Close" onPress={close} />
            </View>
            </AdaptiveOverlayFrame>
          </View>
        </AdaptiveSheetContainer>
      ) : null,
  };
}

export function ThreadInspectorHistory(props: {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
}) {
  const history = useThreadHistoryMenu(props.environmentId, props.threadId);
  if (history.actions.length === 0) return null;
  const onPressAction = ({ nativeEvent }: { readonly nativeEvent: { readonly event: string } }) =>
    history.select(nativeEvent.event);
  return (
    <>
      {Platform.OS === "android" ? (
        // The Compose icon button is the one accessible button, so it opens the menu itself.
        <AndroidAnchoredMenu actions={history.actions} onPressAction={onPressAction}>
          {(open) => (
            <IconButton icon="ellipsis" accessibilityLabel="Thread actions" onPress={open} />
          )}
        </AndroidAnchoredMenu>
      ) : (
        <Menu actions={history.actions} onPressAction={onPressAction}>
          <IconButton icon="ellipsis" accessibilityLabel="Thread actions" />
        </Menu>
      )}
      {history.dialog}
    </>
  );
}
