import { Platform, Pressable, View } from "react-native";

import { NewThreadButton } from "../../components/NewThreadButton";
import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { EmptyState } from "../../components/ui/EmptyState";
import { FloatingActionButton } from "../../components/ui/FloatingActionButton";
import { useSafeGT } from "../../i18n/safeGT";
import type { WorkspaceTab } from "../workspace/workspace-tabs-state";

export function WorkspaceEmptyDetail(props: {
  readonly tab?: WorkspaceTab | "settings" | "pullRequests";
  readonly onStartNewTask?: () => void;
  readonly onAddConnection?: () => void;
}) {
  const gt = useSafeGT();
  const pullRequests = props.tab === "pullRequests";
  const settings = props.tab === "settings";
  if (props.tab === "inbox" || props.tab === "library") return <View className="flex-1 bg-screen" />;
  return (
    <View
      className={
        Platform.OS === "android"
          ? "flex-1 items-center justify-center px-10"
          : "flex-1 items-center justify-center bg-screen px-10"
      }
    >
      {props.onAddConnection ? (
        <View className="w-full max-w-[430px]">
          <EmptyState
            title={gt("Connect your hub")}
            detail={gt("Scan the QR code your hub shows to see its sessions here.")}
            variant="plain"
            action={
              <FloatingActionButton
                label={gt("Scan QR code")}
                icon="qrcode.viewfinder"
                variant="extended"
                tone="primary"
                onPress={props.onAddConnection}
              />
            }
          />
        </View>
      ) : (
        <View className="max-w-[360px] items-center gap-3">
          <SymbolView
            name="sidebar.left"
            size={34}
            tintColorClassName="accent-icon-subtle"
            type="hierarchical"
          />
          <Text className="text-center text-xl font-goat-semibold">
            {settings
              ? gt("Select a setting")
              : pullRequests
                ? gt("Select a pull request")
                : gt("Select a thread")}
          </Text>
          <Text className="text-center text-base text-foreground-muted">
            {settings
              ? gt("Choose a page from the sidebar.")
              : pullRequests
                ? gt("Choose a pull request from the sidebar to review it.")
                : Platform.OS === "android"
                  ? gt("Choose a thread from the sidebar or start a new thread.")
                  : gt("Choose a thread from the sidebar or start a new task.")}
          </Text>
          {props.onStartNewTask && !pullRequests && !settings ? (
            Platform.OS === "android" ? (
              <NewThreadButton extended className="mt-2" onPress={props.onStartNewTask} />
            ) : (
              <Pressable
                accessibilityRole="button"
                accessibilityLabel={gt("New thread")}
                className="mt-2 min-h-11 flex-row items-center gap-2 rounded-full bg-primary px-5 py-3 active:opacity-70"
                onPress={props.onStartNewTask}
              >
                <Text className="text-base font-goat-semibold text-primary-foreground">
                  {gt("New thread")}
                </Text>
              </Pressable>
            )
          ) : null}
        </View>
      )}
    </View>
  );
}
