import { useNavigation } from "@react-navigation/native";
import type { EnvironmentId } from "@goat2/contracts";
import { Pressable } from "react-native";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { useTurnItemDetail } from "../../state/queries";
import { useWorkspaceState } from "../../state/workspace";
import { artifactResult, type Target } from "./turnArtifactCards.logic";

export function ArtifactChip(props: { readonly target: Target; readonly environmentId: EnvironmentId }) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const workspace = useWorkspaceState();
  const kept = useTurnItemDetail(props.target.result === undefined ? null : { environmentId: props.environmentId, row: props.target.result });
  const item = kept.data?.item;
  const resolved = item?.type === "dynamic_tool" ? artifactResult(item.output) : null;
  const artifactId = props.target.artifactId ?? resolved?.artifactId ?? null;
  const version = props.target.version ?? resolved?.version ?? undefined;
  const title = props.target.title ?? resolved?.title ?? gt("Artifact");
  const machineLabel = workspace.environments.find((env) => env.environmentId === props.environmentId)?.environmentLabel ?? gt("Machine");
  if (artifactId === null) return null;
  return <Pressable testID={"thread-artifact-" + artifactId} accessibilityRole="button" accessibilityLabel={gt("Open {title}", { title })}
    onPress={() => navigation.navigate("ArtifactViewer", { environmentId: String(props.environmentId), machineLabel, artifactId, ...(version === undefined ? {} : { version }) })}
    className="min-h-[44px] rounded-xl border border-border bg-card px-3 py-2"><Text className="text-foreground">{title}</Text></Pressable>;
}
