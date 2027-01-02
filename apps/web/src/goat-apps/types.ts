export type GoatAppSlot = "rail" | "right_dock" | "tab" | "sidebar";

export interface SidebarItem {
  readonly id: string;
  readonly title: string;
  readonly subtitle?: string;
  readonly badgeCount?: number;
  readonly active?: boolean;
  readonly dotColor?: "neutral" | "accent" | "warn";
  readonly openSlot?: "right_dock" | "tab";
  readonly timestamp?: string;
  readonly payload?: unknown;
}

export type AppSidebar =
  | { readonly mode?: "declarative"; readonly items?: readonly SidebarItem[];
      readonly action?: { readonly tool: string; readonly label: string; readonly icon: string } }
  | { readonly mode: "micro_frame"; readonly entry: string; readonly height?: number };

export interface RemoteMcp {
  readonly url: string;
  readonly auth: "bearer_secret" | "oauth2";
  readonly secretSlot?: string | undefined;
}
export type BridgeChange =
  | { method: "set_bridge"; remoteMcp?: RemoteMcp | undefined; network: { allowlist: readonly string[] } }
  | { method: "pin_rail"; slot: "rail" | "sidebar"; pinned: boolean };

export interface GoatAppMcpTool {
  readonly name: string;
  readonly description: string;
  readonly inputSchema?: Readonly<Record<string, unknown>> | undefined;
}

export interface GoatAppPermissions {
  readonly storage: boolean;
  readonly composerChip: boolean;
  readonly network: boolean;
  readonly localAgent: boolean;
  readonly bots: boolean;
  readonly externalAcp: boolean;
}

export interface GoatAppLevel1Runtime {
  readonly entry: string;
  readonly bundleMaxBytes: number;
  readonly wasm: boolean;
}

export interface GoatAppSidecarSpec {
  readonly command: string;
  readonly args: readonly string[];
  readonly idleTimeoutSecs: number;
}

export interface GoatAppLevel2Runtime {
  readonly entry?: string | undefined;
  readonly sidecar: GoatAppSidecarSpec;
}

export interface GoatAppManifest {
  readonly schemaVersion: 1;
  readonly id: string;
  readonly slug: string;
  readonly name: string;
  readonly description: string;
  readonly version: string;
  readonly level: 1 | 2;
  readonly runtime: (GoatAppLevel1Runtime | GoatAppLevel2Runtime | { readonly remoteMcp: RemoteMcp }) & {
    readonly remoteMcp?: RemoteMcp;
  };
  readonly network?: { readonly allowlist: readonly string[] };
  readonly secrets?: readonly { readonly slot: string; readonly label: string;
    readonly target: "remote_mcp_bearer" | "sidecar_env" | "webhook_hmac" }[];
  readonly webhooks?: readonly { readonly id: string; readonly label?: string; readonly secretSlot: string }[];
  readonly ui?: {
    readonly sidebar?: AppSidebar;
    readonly slots: readonly GoatAppSlot[];
    readonly defaultSlot: GoatAppSlot;
    readonly icon: string;
  } | undefined;
  readonly permissions: GoatAppPermissions;
  readonly mcp: {
    readonly namespace: string;
    readonly tools: readonly GoatAppMcpTool[];
  };
  readonly remixOf?: {
    readonly repo: string;
    readonly commitSha: string;
  } | undefined;
}

/** The file of a GitHub release. Its SHA-256 is what pins the code: an author can move a tag and replace a file. */
export interface GoatAppRelease {
  readonly tag: string;
  readonly assetName: string;
  readonly assetSha256: string;
  readonly commitSha?: string | undefined;
  readonly publishedAt?: string | undefined;
}

export interface InstalledGoatApp {
  readonly railPinned?: boolean;
  readonly sidebarPinned?: boolean;
  readonly sidebarItems?: readonly SidebarItem[];
  readonly manifest: GoatAppManifest;
  readonly permissions: GoatAppPermissions;
  readonly source: {
    readonly kind: "catalog" | "github" | "github_release" | "local" | "local_dir";
    readonly repoUrl?: string | undefined;
    readonly commitSha?: string | undefined;
    readonly releaseTag?: string | undefined;
    readonly assetName?: string | undefined;
    readonly assetSha256?: string | undefined;
  };
  /** Grows on the host with every change of any app. This is the one of the app's last change. */
  readonly revision?: number | undefined;
  readonly installedAtMs: number;
  readonly updatedAtMs: number;
  readonly renderUrl?: string | undefined;
  readonly bridgeHandle?: string | undefined;
  readonly frameGeneration?: number | undefined;
  readonly remix?: {
    readonly active: boolean;
    readonly modifiedFiles: readonly string[];
    readonly diffSummary: string;
    readonly updatedAtMs: number;
  } | undefined;
  readonly bundleId?: string | undefined;
  readonly notGranted?: readonly string[] | undefined;
  readonly sidecarConsentAccepted?: boolean | undefined;
}

export interface CatalogEntry {
  readonly id: string;
  readonly repoUrl: string;
  readonly pinnedSha: string;
  /** What GOAT installed before. Whoever has one of these is offered the update, and nobody who chose another commit is. */
  readonly formerShas: readonly string[];
  /** What is installed instead of the commit, which is the one that the release was made from. */
  readonly release?: GoatAppRelease | undefined;
  readonly manifest: GoatAppManifest;
}

export interface ComposerAppChip {
  readonly appId: string;
  readonly kind: string;
  readonly id: string;
  readonly label: string;
  readonly summary?: string | undefined;
  readonly meta?: Readonly<Record<string, unknown>> | undefined;
}

export interface KvChangedEvent {
  readonly key: string;
  readonly rev: number;
  readonly op: "set" | "delete";
  readonly source: string;
}

export interface GitHubImportPreview {
  readonly repoUrl: string;
  readonly commitSha: string;
  readonly manifest: GoatAppManifest;
  readonly bundleId?: string | undefined;
  readonly bundleBytes?: number | undefined;
  readonly shaVerified: boolean;
}

export interface PublishPrepareResult {
  readonly appId: string;
  readonly visibility: "private" | "public";
  readonly repoName: string;
  readonly files: readonly string[];
  readonly excludedUserDataKeys: number;
  readonly commitMessage: string;
  readonly preparedAtMs: number;
}

export interface LocalRemixResult {
  readonly appId: string;
  readonly overlayPath: string;
  readonly modifiedFiles: readonly string[];
  readonly diffSummary: string;
  readonly updatedAtMs: number;
}

export interface AppToolCallEvent {
  readonly type: "app_tool_call";
  readonly callId: string;
  readonly appId: string;
  readonly tool: string;
  readonly args: Readonly<Record<string, unknown>>;
}

export interface AppToolResultPayload {
  readonly callId: string;
  readonly ok: boolean;
  readonly value?: unknown;
  readonly code?: string | undefined;
  readonly message?: string | undefined;
}

export interface AppOpenRender {
  readonly renderUrl: string;
  readonly expiresAt: number;
  readonly artifactId: string;
  readonly version: number;
  readonly versionId: string;
  readonly contentSha256: string;
  readonly frameGeneration: number;
  /** The app as the host had it when it opened the page. A host whose apps have no revision does not say it. */
  readonly app?: InstalledGoatApp | undefined;
  readonly bridgeHandle?: string | undefined;
  readonly capabilities: {
    readonly storage?: boolean | undefined;
    readonly ai?: boolean | undefined;
    readonly composerChip?: boolean | undefined;
    readonly tools?: boolean | undefined;
  };
  readonly composerChip?: boolean | undefined;
  readonly tools?: boolean | undefined;
}

export type AppStoragePollEvent =
  | ({ readonly type: "kv_changed" } & KvChangedEvent)
  | AppToolCallEvent;

export interface AppStorageEventsBatch {
  readonly seq: number;
  readonly reset?: boolean | undefined;
  readonly events: readonly AppStoragePollEvent[];
}

/** What a page of the app may reach for as long as it is loaded: the network at all, and the addresses there. */
export const reachOf = ({ manifest, permissions: { network } }: InstalledGoatApp) => network ? ["network", ...(manifest.network?.allowlist ?? [])] : [];

/** Whether an app lost something since `loaded` that its page may reach. Only loading the page again takes it away there. */
export const hasLostReach = (loaded: InstalledGoatApp, now: InstalledGoatApp) => reachOf(loaded).some((address) => !reachOf(now).includes(address));

export const PINNED_SHA_PATTERN = /^[0-9a-f]{40}$/i;

export function isValidCommitSha(sha: string): boolean {
  return PINNED_SHA_PATTERN.test(sha.trim());
}

/** GOAT gives apps no Vault secrets and takes no webhooks for them yet. */
/** Whether the app has parts that need a remote server, a Vault secret or a webhook. */
export function needsUnsupported({ runtime, secrets, webhooks }: GoatAppManifest): boolean {
  return Boolean(runtime.remoteMcp || secrets?.length || webhooks?.length);
}

export function isLevel2Runtime(
  runtime: GoatAppManifest["runtime"],
): runtime is GoatAppLevel2Runtime {
  return !!runtime && "sidecar" in runtime && !!runtime.sidecar;
}

export function sanitizeComposerAppChip(raw: unknown): ComposerAppChip | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  const appId = typeof obj.appId === "string" ? obj.appId.trim().slice(0, 128) : "";
  const kind = typeof obj.kind === "string" ? obj.kind.trim().slice(0, 64) : "";
  const id = typeof obj.id === "string" ? obj.id.trim().slice(0, 128) : "";
  const label = typeof obj.label === "string" ? obj.label.trim().slice(0, 200) : "";
  if (!appId || !kind || !id || !label) return null;
  const summary =
    typeof obj.summary === "string" && obj.summary.trim().length > 0
      ? obj.summary.trim().slice(0, 500)
      : undefined;
  const meta =
    obj.meta && typeof obj.meta === "object" && !Array.isArray(obj.meta)
      ? (obj.meta as Readonly<Record<string, unknown>>)
      : undefined;
  return {
    appId,
    kind,
    id,
    label,
    ...(summary !== undefined ? { summary } : {}),
    ...(meta !== undefined ? { meta } : {}),
  };
}
