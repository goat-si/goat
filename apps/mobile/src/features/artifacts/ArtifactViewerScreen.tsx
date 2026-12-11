import { useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { EnvironmentId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { useWorkspaceState } from "../../state/workspace";
import { useAtomCommand } from "../../state/use-atom-command";
import { useSafeGT } from "../../i18n/safeGT";
import { AppText as Text } from "../../components/ui/AppText";
import { submittedThreadParams } from "../threads/thread-route-state";
import { ArtifactsBrowser } from "./ArtifactsBrowser";
import { getArtifactCommand } from "./artifactsClient";
import type { ArtifactRecord } from "./artifactsModel";

export function ArtifactViewerScreen({ route }: StaticScreenProps<{
  environmentId: string;
  machineLabel: string;
  artifact?: ArtifactRecord;
  artifactId?: string;
  version?: number;
  showActions?: boolean;
}>) {
  const navigation = useNavigation();
  const gt = useSafeGT();
  const workspace = useWorkspaceState();
  const insets = useSafeAreaInsets();
  const environmentId = EnvironmentId.make(route.params.environmentId);
  const connected = workspace.environments.some((env) => env.environmentId === environmentId && env.connectionState === "connected");
  const get = useAtomCommand(getArtifactCommand, { reportFailure: false });
  const getRef = useRef(get);
  useLayoutEffect(() => { getRef.current = get; });
  const [artifact, setArtifact] = useState<ArtifactRecord | null>(route.params.artifact ?? null);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    if (route.params.artifact !== undefined) { setArtifact(route.params.artifact); return; }
    const artifactId = route.params.artifactId;
    if (!artifactId || !connected) { setFailed(true); return; }
    let active = true;
    setFailed(false);
    void getRef.current({ environmentId, input: { artifactId } }).then((result) => {
      if (!active) return;
      if (AsyncResult.isSuccess(result)) setArtifact(result.value.artifact);
      else setFailed(true);
    });
    return () => { active = false; };
  }, [route.params.artifact, route.params.artifactId, connected, environmentId, attempt]);
  return (
    <View className="flex-1 bg-screen" style={{ paddingTop: insets.top, paddingBottom: insets.bottom }}>
      {artifact === null ? (
        <View className="gap-3 p-4">
          <Pressable onPress={() => navigation.goBack()}><Text className="text-foreground">{gt("Back to artifacts")}</Text></Pressable>
          <Text className="text-foreground">{failed ? gt("Could not load artifacts") : gt("Opening artifact...")}</Text>
          {failed && connected ? <Pressable onPress={() => setAttempt((value) => value + 1)}><Text className="text-foreground">{gt("Retry")}</Text></Pressable> : null}
        </View>
      ) : (
        <ArtifactsBrowser environmentId={environmentId} machineLabel={route.params.machineLabel}
          connected={connected} searchQuery="" initialArtifact={artifact} initialActions={route.params.showActions} initialVersion={route.params.version}
          onBack={() => navigation.goBack()}
          onSelectThread={(thread) => navigation.navigate("Thread", submittedThreadParams(thread.environmentId, thread.id))} />
      )}
    </View>
  );
}
