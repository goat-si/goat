import { Platform, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { useSafeGT } from "../../i18n/safeGT";
import type { WorkspaceConnectionState } from "../../state/workspaceModel";

/** What the sidebar's thread list says when it has no rows. */
export function ThreadNavigationSidebarEmpty(props: {
  readonly catalogState: WorkspaceConnectionState;
  readonly searchQuery: string;
  readonly searchPending: boolean;
  readonly searchFailed: boolean;
  readonly projectScopeTitle: string | null;
  readonly onOpenEnvironmentSettings: () => void;
}) {
  const gt = useSafeGT();
  const { catalogState } = props;
  const showAddEnvironment =
    !catalogState.isLoadingConnections &&
    !catalogState.hasReadyEnvironment &&
    !catalogState.hasConnectingEnvironment;
  return (
    <View>
      <Text
        className={
          Platform.OS === "android"
            ? "px-4 py-4 text-center text-sm text-drawer-foreground-muted"
            : "px-2 py-4 text-sm text-drawer-foreground-muted"
        }
      >
        {catalogState.isLoadingConnections
          ? gt("Loading threads…")
          : showAddEnvironment
            ? gt("No environments connected")
            : props.searchQuery.trim().length > 0
              ? props.searchPending
                ? gt("Searching thread messages…")
                : props.searchFailed
                  ? gt("Couldn't search thread messages")
                  : gt("No matching threads")
              : props.projectScopeTitle !== null
                ? gt("No threads in {scope}", { scope: props.projectScopeTitle })
                : gt("No threads yet")}
      </Text>
      {showAddEnvironment ? (
        <View className={Platform.OS === "android" ? "self-center" : "px-2"}>
          <Button
            tone="primary"
            icon="plus"
            label={gt("Add environment")}
            onPress={props.onOpenEnvironmentSettings}
          />
        </View>
      ) : null}
    </View>
  );
}
