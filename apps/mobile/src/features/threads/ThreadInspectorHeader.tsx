import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { View } from "react-native";
import { IconButton } from "../../components/ui/IconButton";
import { SheetHeader } from "../../components/ui/SheetHeader";
import { NATIVE_LIQUID_GLASS_SUPPORTED } from "../../native/native-glass";
import { NativeStackScreenOptions } from "../../native/StackHeader";
import { ThreadInspectorHistory } from "./useThreadHistoryMenu";

export interface ThreadInspectorPresentation {
  readonly onClose: () => void;
  readonly onMaximize?: () => void;
}

export function ThreadInspectorHeader(
  props: ThreadInspectorPresentation & {
    readonly title: string;
    readonly subtitle?: string;
    readonly environmentId: EnvironmentId | null;
    readonly threadId: ThreadId | null;
  },
) {
  return (
    <>
      <NativeStackScreenOptions
        options={{ headerShown: true, headerTransparent: NATIVE_LIQUID_GLASS_SUPPORTED }}
      />
      <SheetHeader
        title={props.title}
        subtitle={props.subtitle}
        onClose={props.onClose}
        accessibilityLabel="Close thread preview"
        trailing={
          <View className="flex-row items-center">
            {props.environmentId && props.threadId ? (
              <ThreadInspectorHistory
                environmentId={props.environmentId}
                threadId={props.threadId}
              />
            ) : null}
            {props.onMaximize ? (
              <IconButton
                icon="arrow.up.left.and.arrow.down.right"
                accessibilityLabel="Maximize thread"
                onPress={props.onMaximize}
              />
            ) : null}
          </View>
        }
      />
    </>
  );
}
