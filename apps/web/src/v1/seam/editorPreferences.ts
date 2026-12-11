// Seam (lane F, wp7 / neon desktop open): replaces v1 apps/web/src/editorPreferences.ts @916b5cc.
// Uses GOAT 2's desktop editor discovery and shellEnvironment.openInEditor bridge.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import {
  AuthOrchestrationOperateScope,
  EDITORS,
  EditorId,
  EnvironmentAuthorizationError,
  EnvironmentId,
} from "@goat2/contracts";
import {
  mapAtomCommandResult,
  type AtomCommandResult,
} from "@goat2/client-runtime/state/runtime";
import * as Cause from "effect/Cause";
import * as Schema from "effect/Schema";
import { AsyncResult } from "effect/reactivity";
import { getLocalStorageItem, setLocalStorageItem, useLocalStorage } from "../hooks/useLocalStorage";
import { editorLabelForPlatform } from "../editorLabels";
import { announce } from "../lib/announce";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { useAtomCommand } from "../state/use-atom-command";
import { threadKeyParts } from "../../host/threadIdentity";
import { useRemoteThreadMachine } from "./goat2/remote/RemoteSurfaceNotice";
import { useTimelineThreadId } from "./goat2/timeline/threadContext";
import { GOAT2_ENVIRONMENT_ID } from "./goat2/environment";
import { readEnvironmentScope } from "./state/session";
import {
  loadDesktopAvailableEditors,
  readDesktopAvailableEditorsSnapshot,
  shellEnvironment,
  useDesktopAvailableEditors,
} from "./state/shell";

const LAST_EDITOR_KEY = "goat:last-editor";

export class PreferredEditorEnvironmentRequiredError extends Schema.TaggedError<PreferredEditorEnvironmentRequiredError>()(
  "PreferredEditorEnvironmentRequiredError",
  {
    targetPath: Schema.String,
  },
) {
  override get message(): string {
    return `Cannot open ${this.targetPath} because no environment is selected.`;
  }
}

export class PreferredEditorUnavailableError extends Schema.TaggedError<PreferredEditorUnavailableError>()(
  "PreferredEditorUnavailableError",
  {
    environmentId: EnvironmentId,
    targetPath: Schema.String,
    availableEditorIds: Schema.Array(EditorId),
  },
) {
  override get message(): string {
    return `No available editor can open ${this.targetPath} in environment ${this.environmentId}.`;
  }
}

export function usePreferredEditor(
  availableEditors: ReadonlyArray<EditorId>,
): readonly [EditorId | null, (editor: EditorId) => void] {
  const desktopEditors = useDesktopAvailableEditors().editors;
  const effectiveAvailable = availableEditors.length > 0 ? availableEditors : desktopEditors;
  const [lastEditor, setLastEditor] = useLocalStorage(LAST_EDITOR_KEY, null, EditorId);

  const effectiveEditor =
    lastEditor && effectiveAvailable.includes(lastEditor)
      ? lastEditor
      : (EDITORS.find((editor) => effectiveAvailable.includes(editor.id))?.id ?? null);

  return [effectiveEditor, setLastEditor] as const;
}

function resolveAndPersistPreferredEditor(availableEditors: readonly EditorId[]): EditorId | null {
  const availableEditorIds = new Set(availableEditors);
  let stored: EditorId | null = null;
  try {
    stored = getLocalStorageItem(LAST_EDITOR_KEY, EditorId);
  } catch {
    stored = null;
  }
  if (stored && availableEditorIds.has(stored)) return stored;
  const editor = EDITORS.find((candidate) => availableEditorIds.has(candidate.id))?.id ?? null;
  if (editor) {
    try {
      setLocalStorageItem(LAST_EDITOR_KEY, editor, EditorId);
    } catch {
      // Blocked or full storage must not prevent opening the resolved editor.
    }
  }
  return editor ?? null;
}

/** True when a scoped thread id refers to a thread running on a remote machine. */
export function isRemoteThreadKey(threadId: string | null | undefined): boolean {
  return Boolean(threadId && threadKeyParts(threadId) !== null);
}

export function useOpenInPreferredEditor(
  environmentId: EnvironmentId | null,
  availableEditors: readonly EditorId[],
  projectRoot?: string,
  threadId?: string | null,
) {
  const openInEditor = useAtomCommand(shellEnvironment.openInEditor, {
    reportFailure: false,
  });
  const desktopEditors = useDesktopAvailableEditors().editors;
  const timelineThreadId = useTimelineThreadId();
  const activeThreadId = threadId ?? timelineThreadId;
  const isRemoteThread =
    useRemoteThreadMachine(activeThreadId) !== null || isRemoteThreadKey(activeThreadId);

  return async (
    targetPath: string,
  ): Promise<
    AtomCommandResult<
      EditorId,
      | Error
      | PreferredEditorEnvironmentRequiredError
      | PreferredEditorUnavailableError
      | EnvironmentAuthorizationError
    >
  > => {
    if (isRemoteThread) {
      return AsyncResult.failure(
        Cause.fail(
          new EnvironmentAuthorizationError({
            requiredScope: AuthOrchestrationOperateScope,
            message: "Cannot open files from a remote machine in a local editor.",
          }),
        ),
      );
    }
    if (environmentId === null) {
      return AsyncResult.failure(
        Cause.fail(
          new PreferredEditorEnvironmentRequiredError({
            targetPath,
          }),
        ),
      );
    }
    if (!readEnvironmentScope(environmentId, AuthOrchestrationOperateScope)) {
      return AsyncResult.failure(
        Cause.fail(
          new EnvironmentAuthorizationError({
            requiredScope: AuthOrchestrationOperateScope,
            message: "This connection cannot open an editor on this environment.",
          }),
        ),
      );
    }
    let effectiveEditors: readonly EditorId[] =
      availableEditors.length > 0 ? availableEditors : desktopEditors;
    if (effectiveEditors.length === 0) {
      effectiveEditors = (await loadDesktopAvailableEditors()).editors;
    }
    const editor = resolveAndPersistPreferredEditor(effectiveEditors);
    if (!editor) {
      return AsyncResult.failure(
        Cause.fail(
          new PreferredEditorUnavailableError({
            environmentId,
            targetPath,
            availableEditorIds: effectiveEditors,
          }),
        ),
      );
    }
    const result = await openInEditor({
      environmentId,
      input: {
        cwd: targetPath,
        editor,
        ...(projectRoot ? { projectRoot } : {}),
      },
    });
    return mapAtomCommandResult(result, () => editor);
  };
}

/** True when the desktop Electron bridge exposes openInEditor for editor.openFavorite shortcuts. */
export function hasFavoriteEditorBridge(): boolean {
  return typeof window !== "undefined" && typeof window.goat2Desktop?.openInEditor === "function";
}

/** Imperative counterpart to OpenInPicker's editor.openFavorite handler (W8-4) for active threads without an open popover. */
export async function openPathInFavoriteEditor(
  targetPath: string,
  options?: { readonly projectRoot?: string | undefined; readonly environmentId?: EnvironmentId | undefined },
): Promise<boolean> {
  if (!targetPath || !hasFavoriteEditorBridge()) return false;
  const environmentId = options?.environmentId ?? GOAT2_ENVIRONMENT_ID;
  if (!readEnvironmentScope(environmentId, AuthOrchestrationOperateScope)) return false;
  let effectiveEditors = readDesktopAvailableEditorsSnapshot().editors;
  if (effectiveEditors.length === 0) {
    effectiveEditors = (await loadDesktopAvailableEditors()).editors;
  }
  const editor = resolveAndPersistPreferredEditor(effectiveEditors);
  if (!editor) return false;
  const result = await shellEnvironment.openInEditor.run(appAtomRegistry, {
    environmentId,
    input: {
      cwd: targetPath,
      editor,
      ...(options?.projectRoot ? { projectRoot: options.projectRoot } : {}),
    },
  });
  if (result._tag !== "Success") return false;
  const platform = typeof navigator !== "undefined" ? navigator.platform : "";
  announce(`Opened in ${editorLabelForPlatform(editor, platform)}`);
  return true;
}
