import { useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { queryDenied } from "../../persistence/queryDenied";
import { AsyncResult } from "effect/reactivity";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { useArtifactCache } from "./useArtifactCache";
import { useWorkspaceState } from "../../state/workspace";
import { useAtomCommand } from "../../state/use-atom-command";
import { useSafeGT } from "../../i18n/safeGT";
import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText as Text } from "../../components/ui/AppText";
import { submittedThreadParams } from "../threads/thread-route-state";
import { ArtifactsBrowser } from "./ArtifactsBrowser";
import type { ArtifactCache } from "./artifactsCache";
import { getArtifactCommand } from "./artifactsClient";
import type { ArtifactRecord } from "./artifactsModel";

type ViewerProps = StaticScreenProps<{
  environmentId: string;
  machineLabel: string;
  artifact?: ArtifactRecord;
  artifactId?: string;
  version?: number;
  showActions?: boolean;
}>;

export function ArtifactViewerScreen({ route }: ViewerProps) {
  const cache = useArtifactCache(route.params.environmentId);
  const gt = useSafeGT();
  if (cache === "denied") return <Text className="text-foreground-muted">{gt("Could not load artifacts")}</Text>;
  const key = JSON.stringify([route.params.environmentId, route.params.artifactId ?? route.params.artifact?.artifactId]);
  return cache ? <Viewer key={key} route={route} cache={cache} /> : <AppActivityIndicator />;
}

function Viewer({ route, cache }: ViewerProps & { cache: ArtifactCache }) {
  const navigation = useNavigation();
  const gt = useSafeGT();
  const workspace = useWorkspaceState();
  const insets = useSafeAreaInsets();
  const environmentId = EnvironmentId.make(route.params.environmentId);
  const phase = workspace.environments.find((env) => env.environmentId === environmentId)?.connectionState;
  const connected = phase === "connected";
  // The link to the machine is coming up: nothing has failed yet, so wait for it instead of reporting an error.
  const connecting = phase === "connecting" || phase === "reconnecting";
  const get = useAtomCommand(getArtifactCommand, { reportFailure: false });
  const getRef = useRef(get);
  useLayoutEffect(() => { getRef.current = get; });
  const [artifact, setArtifact] = useState<ArtifactRecord | null>(null);
  const [status, setStatus] = useState<"loading" | "waiting" | "failed">("loading");
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    const artifactId = route.params.artifactId ?? route.params.artifact?.artifactId;
    if (!artifactId) { setStatus("failed"); return; }
    // A copy read earlier opens at once, online or not; the viewer refreshes it live once connected.
    const cached = cache.readDetail(artifactId)?.value.artifact
      ?? cache.readList()?.value.find((record) => record.artifactId === artifactId);
    if (cached !== undefined) { setArtifact(cached); return; }
    if (!connected) { setStatus(connecting ? "waiting" : "failed"); return; }
    let active = true;
    setStatus("loading");
    void getRef.current({ environmentId, input: { artifactId } }).then((result) => {
      if (cache.current?.() === false) return;
      if (AsyncResult.isFailure(result) && queryDenied(Cause.squash(result.cause))) cache.clear();
      if (!active) return;
      if (AsyncResult.isSuccess(result)) setArtifact(result.value.artifact);
      else setStatus("failed");
    });
    return () => { active = false; };
  }, [route.params.artifact, route.params.artifactId, cache, connected, connecting, environmentId, attempt]);
  return (
    <View className="flex-1 bg-screen" style={{ paddingTop: insets.top, paddingBottom: insets.bottom }}>
      {artifact === null ? (
        <View className="gap-3 p-4">
          <Pressable onPress={() => navigation.goBack()}><Text className="text-foreground">{gt("Back to artifacts")}</Text></Pressable>
          {status === "waiting" ? (
            <View testID="artifact-viewer-waiting" className="flex-row items-center gap-2">
              <AppActivityIndicator size="small" />
              <Text className="text-sm text-foreground-muted">{gt("Waiting for connection…")}</Text>
            </View>
          ) : (
            <Text className="text-foreground">{status === "failed" ? gt("Could not load artifacts") : gt("Opening artifact...")}</Text>
          )}
          {status === "failed" && connected ? <Pressable onPress={() => setAttempt((value) => value + 1)}><Text className="text-foreground">{gt("Retry")}</Text></Pressable> : null}
        </View>
      ) : (
        <ArtifactsBrowser environmentId={environmentId} machineLabel={route.params.machineLabel}
          connected={connected} connecting={connecting} searchQuery="" initialArtifact={artifact} initialActions={route.params.showActions} initialVersion={route.params.version}
          onBack={() => navigation.goBack()}
          onSelectThread={(thread) => navigation.navigate("Thread", submittedThreadParams(thread.environmentId, thread.id))} />
      )}
    </View>
  );
}
