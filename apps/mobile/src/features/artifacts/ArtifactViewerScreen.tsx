import { useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { EnvironmentId } from "@goat/contracts";
import { ScrollView, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { useWorkspaceState } from "../../state/workspace";
import { submittedThreadParams } from "../threads/thread-route-state";
import { ArtifactsBrowser } from "./ArtifactsBrowser";
import type { ArtifactRecord } from "./artifactsModel";

export function ArtifactViewerScreen({ route }: StaticScreenProps<{
  environmentId: string;
  machineLabel: string;
  artifact: ArtifactRecord;
}>) {
  const navigation = useNavigation();
  const workspace = useWorkspaceState();
  const insets = useSafeAreaInsets();
  const environmentId = EnvironmentId.make(route.params.environmentId);
  const connected = workspace.environments.some((env) => env.environmentId === environmentId && env.connectionState === "connected");
  return (
    <View className="flex-1 bg-screen" style={{ paddingTop: insets.top }}>
      <ScrollView contentContainerStyle={{ flexGrow: 1, paddingBottom: insets.bottom }}>
        <ArtifactsBrowser environmentId={environmentId} machineLabel={route.params.machineLabel}
          connected={connected} searchQuery="" initialArtifact={route.params.artifact}
          onBack={() => navigation.goBack()}
          onSelectThread={(thread) => navigation.navigate("Thread", submittedThreadParams(thread.environmentId, thread.id))} />
      </ScrollView>
    </View>
  );
}
