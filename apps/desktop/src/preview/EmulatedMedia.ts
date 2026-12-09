// The emulated CSS media features of a preview guest (2026-12-09), shared by the preview's own theme toggle
// (ControlSession.sendColorScheme) and the agent's tab.emulate: Emulation.setEmulatedMedia replaces every feature at
// once, so both compose their features here. No imports: ControlSession loads with the subsystems.

/** The preview tab's own theme (the browser pane toggle); "system" means no override. */
export type PreviewColorScheme = "system" | "light" | "dark";

export interface MediaFeature {
  readonly name: "prefers-color-scheme" | "prefers-reduced-motion";
  readonly value: string;
}

export interface AgentMedia {
  readonly colorScheme?: "light" | "dark" | "no-preference";
  readonly reducedMotion?: "reduce" | "no-preference";
}

/**
 * The features to send: the agent's color scheme wins while it lasts, otherwise the preview's theme ("system" is no
 * override, ""); reduced motion only while the agent sets it (leaving it out clears it).
 */
export function composeMediaFeatures(agent: AgentMedia | null, preview: PreviewColorScheme): ReadonlyArray<MediaFeature> {
  return [
    { name: "prefers-color-scheme", value: agent?.colorScheme ?? (preview === "system" ? "" : preview) },
    ...(agent?.reducedMotion !== undefined ? [{ name: "prefers-reduced-motion" as const, value: agent.reducedMotion }] : []),
  ];
}

/** The agent's media overrides per guest (webContents id). */
const agentMedia = new Map<number, AgentMedia>();

/** What setEmulatedMedia must carry for this guest now. */
export function mediaFeaturesFor(webContentsId: number, preview: PreviewColorScheme): ReadonlyArray<MediaFeature> {
  return composeMediaFeatures(agentMedia.get(webContentsId) ?? null, preview);
}

/** Records (or with null / no media fields forgets) the agent's media for a guest. */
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
