// Seam (lane F, wp7 / neon desktop open): replaces v1 apps/web/src/state/shell.ts @916b5cc.
// Bridges shell.openInEditor and editor discovery onto GOAT 2's Electron preload (window.goat2Desktop).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useEffect, useState } from "react";
import { EDITORS, type EditorId, type EnvironmentId, type FileManagerRevealKind, type LaunchEditorInput } from "@goat/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import type { AtomCommand } from "@goat/client-runtime/state/runtime";

export interface DesktopAvailableEditorsSnapshot {
  readonly editors: ReadonlyArray<EditorId>;
  readonly revealKind: FileManagerRevealKind | null;
}

export interface DesktopOpenInEditorPayload {
  readonly path: string;
  readonly editor: EditorId;
  readonly line?: number;
  readonly col?: number;
  readonly projectRoot?: string;
  readonly reveal?: boolean;
}

interface Goat2DesktopShellBridge {
  readonly platform?: string;
  readonly getAvailableEditors?: () => Promise<{
    readonly editors: ReadonlyArray<string>;
    readonly revealKind: FileManagerRevealKind | null;
  }>;
  readonly openInEditor?: (input: DesktopOpenInEditorPayload) => Promise<void>;
  readonly revealInFinder?: (path: string) => Promise<void>;
}

const VALID_EDITOR_IDS = new Set<string>(EDITORS.map((editor) => editor.id));
const EMPTY_SNAPSHOT: DesktopAvailableEditorsSnapshot = { editors: [], revealKind: null };

function readDesktopShellBridge(): Goat2DesktopShellBridge | null {
  if (typeof window === "undefined") return null;
  const bridge = (window as { goat2Desktop?: Goat2DesktopShellBridge }).goat2Desktop;
  return bridge ?? null;
}

function normalizeSnapshot(raw: {
  readonly editors?: ReadonlyArray<string>;
  readonly revealKind?: FileManagerRevealKind | null;
} | null | undefined): DesktopAvailableEditorsSnapshot {
  if (!raw || !Array.isArray(raw.editors)) return EMPTY_SNAPSHOT;
  const editors = raw.editors.filter((id): id is EditorId => typeof id === "string" && VALID_EDITOR_IDS.has(id));
  const revealKind =
    raw.revealKind === "finder" || raw.revealKind === "file-explorer" || raw.revealKind === "files"
      ? raw.revealKind
      : null;
  return { editors, revealKind };
}

let cachedBridge: Goat2DesktopShellBridge | null | undefined;
let cachedSnapshot: DesktopAvailableEditorsSnapshot | null = null;
let inflightLoad: Promise<DesktopAvailableEditorsSnapshot> | null = null;
const listeners = new Set<() => void>();

function notifyListeners(): void {
  for (const listener of listeners) listener();
}

function syncBridgeCache(bridge: Goat2DesktopShellBridge | null): void {
  if (bridge !== cachedBridge) {
    cachedBridge = bridge;
    cachedSnapshot = null;
    inflightLoad = null;
  }
}

export function resetDesktopEditorsCacheForTest(): void {
  cachedBridge = undefined;
  cachedSnapshot = null;
  inflightLoad = null;
}

export function readDesktopAvailableEditorsSnapshot(): DesktopAvailableEditorsSnapshot {
  const bridge = readDesktopShellBridge();
  syncBridgeCache(bridge);
  return cachedSnapshot ?? EMPTY_SNAPSHOT;
}

export async function loadDesktopAvailableEditors(): Promise<DesktopAvailableEditorsSnapshot> {
  const bridge = readDesktopShellBridge();
  syncBridgeCache(bridge);
  if (!bridge?.getAvailableEditors) {
    cachedSnapshot = EMPTY_SNAPSHOT;
    return EMPTY_SNAPSHOT;
  }
  if (cachedSnapshot !== null) return cachedSnapshot;
  if (inflightLoad !== null) return inflightLoad;
  inflightLoad = bridge
    .getAvailableEditors()
    .then((raw) => {
      const normalized = normalizeSnapshot(raw);
      if (cachedBridge === bridge) {
        cachedSnapshot = normalized;
        inflightLoad = null;
        notifyListeners();
      }
      return normalized;
    })
    .catch(() => {
      if (cachedBridge === bridge) {
        inflightLoad = null;
      }
      return EMPTY_SNAPSHOT;
    });
  return inflightLoad;
}

export function useDesktopAvailableEditors(): DesktopAvailableEditorsSnapshot {
  const [snapshot, setSnapshot] = useState<DesktopAvailableEditorsSnapshot>(() =>
    readDesktopAvailableEditorsSnapshot(),
  );

  useEffect(() => {
    const sync = () => setSnapshot(readDesktopAvailableEditorsSnapshot());
    listeners.add(sync);
    void loadDesktopAvailableEditors().then((loaded) => {
      setSnapshot(loaded);
    });
    return () => {
      listeners.delete(sync);
    };
  }, []);

  return snapshot;
}

export interface ShellOpenInEditorRequest {
  readonly environmentId: EnvironmentId;
  readonly input: LaunchEditorInput;
}

const unavailable = new Error("GOAT 2 desktop bridge is not available to open files in an editor.");

export const shellEnvironment: {
  readonly openInEditor: AtomCommand<ShellOpenInEditorRequest, void, Error>;
} = {
  openInEditor: {
    label: "shellEnvironment:openInEditor",
    run: async (_registry, request) => {
      const bridge = readDesktopShellBridge();
      if (!bridge) {
        return AsyncResult.failure(Cause.fail(unavailable));
      }
      const { input } = request;
      try {
        if (input.editor === "file-manager" && input.reveal === true && bridge.revealInFinder) {
          await bridge.revealInFinder(input.cwd);
          return AsyncResult.success(undefined);
        }
        if (bridge.openInEditor) {
          await bridge.openInEditor({
            path: input.cwd,
            editor: input.editor,
            ...(input.projectRoot !== undefined ? { projectRoot: input.projectRoot } : {}),
            ...(input.reveal !== undefined ? { reveal: input.reveal } : {}),
          });
          return AsyncResult.success(undefined);
        }
        return AsyncResult.failure(Cause.fail(unavailable));
      } catch (error) {
        return AsyncResult.failure(Cause.fail(error instanceof Error ? error : new Error(String(error))));
      }
    },
  },
};
