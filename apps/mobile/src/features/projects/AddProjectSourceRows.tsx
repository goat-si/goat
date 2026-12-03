import type { EnvironmentConnectionPhase } from "@goat/client-runtime/connection";
import { useGT } from "../../i18n/I18nProvider";
import { useConnectHubEntryLabel } from "../connection/useConnectHubEntryLabel";
import { Button } from "../../components/ui/Button";
import { StackActions, useNavigation } from "@react-navigation/native";
import { Platform, View } from "react-native";
import { AppText as Text } from "../../components/ui/AppText";
import { ListRow } from "./AddProjectListParts";
import {
  addProjectRemoteSourceLabel,
  type AddProjectRemoteSource,
} from "@goat/client-runtime/operations/projects";
import type { EnvironmentId } from "@goat/contracts";
import { SymbolView } from "../../components/ui/AppSymbol";
import { SourceControlIcon } from "./SourceControlIcon";
import { sourceControlClients } from "@goat/client-runtime/source-control-clients";

export function EmptyEnvironmentState() {
  const gt = useGT();
  const navigation = useNavigation();
  const connectHubLabel = useConnectHubEntryLabel();
  return (
    <View className="items-center gap-3 rounded-2xl bg-grouped-card px-5 py-8">
      <Text className="text-center text-lg font-goat-bold">{gt("Environment unavailable")}</Text>
      <Text className="text-center text-sm leading-normal text-foreground-muted">
        {gt("Start or reconnect an environment before adding a project.")}
      </Text>
      <View className="mt-1">
        <Button
          label={connectHubLabel}
          tone="primary"
          onPress={() => navigation.dispatch(StackActions.replace("ConnectionsNew"))}
        />
      </View>
    </View>
  );
}

export function SourceControlRow(props: {
  readonly source: AddProjectRemoteSource;
  readonly selectedEnvironmentId: EnvironmentId;
  readonly ready: boolean;
  readonly hint: string;
  readonly isFirst: boolean;
}) {
  const gt = useGT();
  const navigation = useNavigation();
  const title =
    props.source === "url"
      ? gt("Git URL")
      : gt("{provider} repository", { provider: addProjectRemoteSourceLabel(props.source) });
  const subtitle =
    props.source === "url"
      ? gt("Clone from a remote URL")
      : gt("Clone {provider} {hint}", {
          provider: addProjectRemoteSourceLabel(props.source),
          hint: props.hint,
        });
  const icon =
    props.source === "url" ? (
      <SymbolView
        name="link"
        size={Platform.OS === "android" ? 24 : 17}
        tintColorClassName="accent-icon"
        type="monochrome"
      />
    ) : (
      <SourceControlIcon
        icon={sourceControlClients.get(props.source).icon}
        size={Platform.OS === "android" ? 24 : 18}
        colorClassName="accent-icon"
      />
    );
  if (!props.ready) {
    return (
      <ListRow title={title} subtitle={props.hint} icon={icon} disabled isFirst={props.isFirst} />
    );
  }
  return (
    <ListRow
      title={title}
      subtitle={subtitle}
      icon={icon}
      isFirst={props.isFirst}
      onPress={() =>
        navigation.dispatch(
          StackActions.push("AddProjectRepository", {
            environmentId: props.selectedEnvironmentId,
            source: props.source,
          }),
        )
      }
    />
  );
}

export function projectConnectionStatus(
  gt: ReturnType<typeof useGT>,
  phase: EnvironmentConnectionPhase,
  error: string | null,
) {
  switch (phase) {
    case "available":
      return gt("Available");
    case "connecting":
      return gt("Connecting…");
    case "connected":
      return gt("Connected");
    case "offline":
      return gt("Offline");
    case "unsupported":
      return gt("Client not supported");
    case "reconnecting":
      return error
        ? gt("Failed to connect. Reconnecting… Reason: {error}", { error })
        : gt("Reconnecting…");
    case "error":
      return error ? gt("Connection failed. Reason: {error}", { error }) : gt("Connection failed");
  }
}
