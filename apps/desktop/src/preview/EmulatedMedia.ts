// Emulation.setEmulatedMedia replaces all features, so merge agent overrides with the preview theme on every change.
// Keep this module import-free because ControlSession loads with the subsystems.

export type PreviewColorScheme = "system" | "light" | "dark";

export interface MediaFeature {
  readonly name: "prefers-color-scheme" | "prefers-reduced-motion";
  readonly value: string;
}

export interface AgentMedia {
  readonly colorScheme?: "light" | "dark" | "no-preference";
  readonly reducedMotion?: "reduce" | "no-preference";
}

export function composeMediaFeatures(agent: AgentMedia | null, preview: PreviewColorScheme): ReadonlyArray<MediaFeature> {
  return [
    { name: "prefers-color-scheme", value: agent?.colorScheme ?? (preview === "system" ? "" : preview) },
    ...(agent?.reducedMotion !== undefined ? [{ name: "prefers-reduced-motion" as const, value: agent.reducedMotion }] : []),
  ];
}

const agentMedia = new Map<number, AgentMedia>();

export function mediaFeaturesFor(webContentsId: number, preview: PreviewColorScheme): ReadonlyArray<MediaFeature> {
  return composeMediaFeatures(agentMedia.get(webContentsId) ?? null, preview);
}

export function setAgentMedia(webContentsId: number | null, media: AgentMedia | null): void {
  if (webContentsId === null) return;
  if (media?.colorScheme === undefined && media?.reducedMotion === undefined) {
    agentMedia.delete(webContentsId);
    return;
  }
  agentMedia.set(webContentsId, {
    ...(media.colorScheme !== undefined ? { colorScheme: media.colorScheme } : {}),
    ...(media.reducedMotion !== undefined ? { reducedMotion: media.reducedMotion } : {}),
  });
}
