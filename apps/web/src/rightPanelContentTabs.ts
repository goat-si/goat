// Right panel tabs that show one saved item: an artifact, a generated media item or an installed GOAT App.
export type ContentSurface =
  /** One durable artifact; machine null is this machine. */
  | {
      id: `artifact:${string}`;
      kind: "artifact";
      artifactId: string;
      machine: { nodeId: string; name: string } | null;
      title: string;
      /** The version to show (a timeline chip's); absent shows the latest. */
      version?: number;
      /** When this tab was last opened (openArtifact): opening it again shows the asked version again. */
      openedAt?: number;
    }
  | {
      id: `media:${string}`;
      kind: "media";
      threadId: string;
      attachmentId: string;
      title: string;
    }
  | {
      id: `goat-app:${string}`;
      kind: "goat-app";
      appId: string;
      title: string;
      slot?: "right_dock" | "tab";
    };

export interface GoatAppTab {
  readonly appId: string;
  readonly title: string;
  readonly slot?: "right_dock" | "tab" | undefined;
}

export const goatAppSurfaceId = (appId: string) => `goat-app:${appId}` as const;

export interface MediaTab {
  /** The thread that made it and its attachment id (the library resolves the item from these). */
  readonly threadId: string;
  readonly attachmentId: string;
  readonly title: string;
}

const mediaSurfaceId = (attachmentId: string) => `media:${attachmentId}` as const;

export interface ArtifactTab {
  readonly artifactId: string;
  readonly machine: { readonly nodeId: string; readonly name: string } | null;
  readonly title: string;
  /** The version to show; absent shows the latest. */
  readonly version?: number | null;
}

const artifactSurfaceId = (artifactId: string, machineNodeId: string | null) =>
  `artifact:${machineNodeId ?? "local"}:${artifactId}` as const;

export function artifactSurface(tab: ArtifactTab): ContentSurface {
  return {
    id: artifactSurfaceId(tab.artifactId, tab.machine?.nodeId ?? null),
    kind: "artifact",
    artifactId: tab.artifactId,
    machine: tab.machine ? { nodeId: tab.machine.nodeId, name: tab.machine.name } : null,
    title: tab.title,
    ...(tab.version != null ? { version: tab.version } : {}),
    openedAt: Date.now(),
  };
}

export const mediaSurface = (tab: MediaTab): ContentSurface => ({
  id: mediaSurfaceId(tab.attachmentId), kind: "media", threadId: tab.threadId, attachmentId: tab.attachmentId, title: tab.title,
});

export const goatAppSurface = (tab: GoatAppTab): ContentSurface => ({
  id: goatAppSurfaceId(tab.appId), kind: "goat-app", appId: tab.appId, title: tab.title, ...(tab.slot ? { slot: tab.slot } : {}),
});

export const isContentKind = (kind: string | undefined): kind is ContentSurface["kind"] =>
  kind === "artifact" || kind === "media" || kind === "goat-app";

/** A persisted content tab, or none when its saved fields are not valid. */
export function restoreContentSurface(kind: ContentSurface["kind"], saved: unknown): ContentSurface[] {
  const raw = saved as Record<string, unknown>;
  if (typeof raw.title !== "string") return [];
  const { title } = raw;
  if (kind === "media") {
    return typeof raw.threadId === "string" && typeof raw.attachmentId === "string"
      ? [mediaSurface({ threadId: raw.threadId, attachmentId: raw.attachmentId, title })] : [];
  }
  if (kind === "goat-app") {
    const slot = raw.slot === "tab" || raw.slot === "right_dock" ? raw.slot : undefined;
    return typeof raw.appId === "string" ? [goatAppSurface({ appId: raw.appId, title, slot })] : [];
  }
  const machine = raw.machine as Record<string, unknown> | null | undefined;
  const validMachine = machine && typeof machine.nodeId === "string" && typeof machine.name === "string"
    ? { nodeId: machine.nodeId, name: machine.name } : null;
  if (typeof raw.artifactId !== "string" || (machine && !validMachine)) return [];
  const version = typeof raw.version === "number" && Number.isSafeInteger(raw.version) && raw.version > 0 ? raw.version : null;
  return [{
    id: artifactSurfaceId(raw.artifactId, validMachine?.nodeId ?? null),
    kind, artifactId: raw.artifactId, machine: validMachine, title, ...(version !== null ? { version } : {}),
  }];
}
