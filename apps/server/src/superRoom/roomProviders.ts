import {
  resolveProjectProviderInstanceEnabled,
  type ProjectId,
  type RoomProvider,
  type ServerProvider,
  type ServerSettings,
} from "@goat/contracts";
import { readCustomModelEntries } from "@goat/shared/model";
import { resolveProjectSettings } from "@goat/shared/projectSettings";

import { DEV_REPLAY_INSTANCE_ID } from "../provider/devReplayInstance.ts";

export function roomProviders(
  projectId: ProjectId,
  project: Parameters<typeof resolveProjectSettings>[2],
  settings: ServerSettings,
  snapshots: readonly ServerProvider[],
): RoomProvider[] {
  const preferred = resolveProjectSettings(settings, projectId, project).settings
    .defaultModelSelection;
  return snapshots.flatMap((p) => {
    if (
      p.instanceId === DEV_REPLAY_INSTANCE_ID ||
      !p.installed ||
      p.availability === "unavailable" ||
      p.status === "error" ||
      p.status === "disabled" ||
      p.auth.status === "unauthenticated" ||
      !resolveProjectProviderInstanceEnabled(settings, projectId, p.instanceId)
    )
      return [];
    const config = settings.providerInstances[p.instanceId];
    const hidden = settings.providerModelPreferences?.[p.instanceId]?.hiddenModels ?? [];
    const visible = p.models.filter((m) => m.isCustom || !hidden.includes(m.slug));
    const custom = readCustomModelEntries(
      (config?.config as { customModels?: unknown } | undefined)?.customModels,
    );
    const saved =
      preferred?.instanceId === p.instanceId &&
      (visible.some((m) => m.slug === preferred.model) ||
        custom.some((m) => m.slug === preferred.model))
        ? preferred
        : null;
    const model =
      saved?.model ?? visible.find((m) => m.isDefault)?.slug ?? visible[0]?.slug ?? custom[0]?.slug;
    return model
      ? [
          {
            handle: p.instanceId,
            label: config?.displayName ?? p.displayName ?? p.instanceId,
            modelSelection: saved ?? { instanceId: p.instanceId, model },
          },
        ]
      : [];
  });
}
