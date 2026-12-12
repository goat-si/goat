import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import type { EnvironmentId } from "@goat2/contracts";
import { lazy, Suspense } from "react";
import { View } from "react-native";

import { GoatBotBotCaption, goatBotRowGap } from "./GoatBotMessageParts";

// The thread view's artifact chip, loaded only when a chat shows an artifact (as the thread view loads it).
const LazyArtifactChip = lazy(() =>
  import("../threads/TurnArtifactChip").then((module) => ({ default: module.ArtifactChip })),
);

/**
 * An artifact the bot created or updated, as a chip in its chat: tapping it opens the artifact viewer at the version
 * the bot wrote, as the chip under a thread's turn does.
 */
export function GoatBotArtifactRow(props: {
  readonly row: Extract<GoatBotRow, { kind: "artifact" }>;
  readonly environmentId: EnvironmentId | null;
}) {
  const { row } = props;
  if (props.environmentId === null) return null;
  const { artifact } = row;
  return (
    <View className="gap-1.5 self-start" style={{ marginTop: goatBotRowGap(row.groupPosition) }}>
      <Suspense fallback={null}>
        <LazyArtifactChip
          target={{
            key: artifact.artifactId,
            artifactId: artifact.artifactId,
            title: artifact.title,
            version: artifact.version,
          }}
          environmentId={props.environmentId}
        />
      </Suspense>
      <GoatBotBotCaption at={row.createdAt} groupPosition={row.groupPosition} />
    </View>
  );
}
