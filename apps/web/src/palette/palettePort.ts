// GOAT 2 seam (G20): Host port connecting lifted GOAT 1 CommandPalette (@916b5ccc1b2) to live GOAT 2 host state.
// Follows the same install/subscribe pattern as providerPort.ts and inbox/source.ts.
import { subscribeToSet } from "../lib/subscribeToSet.ts";
import type { DirectoryBrowse, DirectoryBrowseEntry, MachineRef, Project, ThreadCard, ProjectCloneSnapshot, SourceControlCloneProtocol } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import type { HostThreadSearcher } from "./search.ts";

export interface PaletteBotEntry {
  readonly botId: string;
  readonly name: string;
  readonly purpose: string;
  readonly role: string;
  readonly threadId: string | null;
}

export interface PaletteHostPort {
  readonly cloneProject?: (input: { remoteUrl: string; destinationPath: string; title?: string; protocol?: SourceControlCloneProtocol }) => Promise<{ readonly ok: true; readonly cloneId: string; readonly snapshot: ProjectCloneSnapshot } | { readonly ok: false; readonly reason?: string; readonly error: string }>;
  readonly cancelProjectClone?: (cloneId: string) => Promise<{ readonly ok: true; readonly applied: boolean } | { readonly ok: false; readonly error: string }>;
  /** `machine`: browse another machine's folders (lane RP, Add project on the New chat's Run on machine). */
  readonly browse: (
    partialPath: string,
    cwd?: string,
    machine?: MachineRef,
  ) => Promise<DirectoryBrowse | { readonly error: { readonly code?: string; readonly reason?: string; readonly message: string } }>;
  /** New folder `name` in the browsed `parentPath` (`machine`: on another machine); absent on a host that cannot. */
  readonly createDirectory?: (
    parentPath: string,
    name: string,
    machine?: MachineRef,
  ) => Promise<DirectoryBrowseEntry | { readonly error: { readonly code?: string; readonly reason?: string; readonly message: string } }>;
  /** `machine`: open or create the folder as a project of another machine (lane RP). */
  readonly openProjectFolder: (
    workspaceRoot: string,
    options?: { readonly createIfMissing: boolean; readonly title: string },
    machine?: MachineRef,
  ) => Promise<{ readonly project: Project; readonly created: boolean } | { readonly error: string }>;
  readonly cards: () => Readonly<Record<string, ThreadCard>>;
  readonly openThread: (threadId: string) => void;
  readonly openNewThread: (intent?: import("../newThreadDraft.ts").NewThreadIntent) => void;
  readonly openBot: (botId: string) => void;
  /** Open the previous (-1) or next (1) bot in the sidebar's order (#4246, bot.previous / bot.next). */
  readonly stepBot?: (direction: 1 | -1) => void;
  readonly projectsUnavailable: () => string | null;
  readonly searcher: HostThreadSearcher | null;
  readonly connected: boolean;
  readonly bots: ReadonlyArray<PaletteBotEntry>;
  readonly cwd?: string | null;
  readonly activeThreadId?: string | null;
  readonly onToggleRightPanel?: () => void;
  /** New chat is the screen behind the palette: Add project then works on the machine its Run on names. */
  readonly isNewChatOpen?: () => boolean;
}

export interface CreatedProjectAlias {
  readonly project: Project;
  readonly created: boolean;
  /** Present when the project was added/opened on a remote machine. */
  readonly machine?: MachineRef;
}

let installedPort: PaletteHostPort | null = null;
let portGeneration = 0;
const listeners = new Set<() => void>();
const createdProjectAliases = new Map<string, CreatedProjectAlias>();

function emit(): void {
  for (const listener of listeners) listener();
}

export function installPalettePort(port: PaletteHostPort | null): void {
  if (installedPort === port) return;
  installedPort = port;
  portGeneration += 1;
  emit();
}

export function currentPalettePort(): PaletteHostPort | null {
  return installedPort;
}

export function palettePortGeneration(): number {
  return portGeneration;
}

export const subscribePalettePort = subscribeToSet(listeners);

const NO_SUBSCRIBE = () => () => {};
const READ_NULL = () => null;

function currentPalettePortConnected(): boolean | null {
  return installedPort === null ? null : installedPort.connected;
}

export function usePalettePort(): PaletteHostPort | null {
  return useSyncExternalStore(subscribePalettePort, currentPalettePort, READ_NULL);
}

// Subscribe only to `connected` so callers like useLocal() do not re-render when V1CommandPalette republishes snapshots.
export function usePalettePortConnected(enabled = true): boolean | null {
  return useSyncExternalStore(
    enabled ? subscribePalettePort : NO_SUBSCRIBE,
    enabled ? currentPalettePortConnected : READ_NULL,
    READ_NULL,
  );
}

/** Records a client-generated v1 projectId against the host's open_project_folder reply so
 * CommandPalette's immediate handleNewThread(scopeProjectRef(env, projectId)) targets the real host project. */
export function recordCreatedProjectAlias(clientProjectId: string, alias: CreatedProjectAlias): void {
  createdProjectAliases.set(clientProjectId, alias);
}

export function consumeCreatedProjectAlias(clientProjectId: string): CreatedProjectAlias | null {
  const hit = createdProjectAliases.get(clientProjectId) ?? null;
  if (hit !== null) createdProjectAliases.delete(clientProjectId);
  return hit;
}

export function clearPalettePortStateForTests(): void {
  createdProjectAliases.clear();
  installPalettePort(null);
}
