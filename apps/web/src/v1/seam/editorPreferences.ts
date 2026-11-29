// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/editorPreferences.ts @916b5cc. No open-in-editor in GOAT 2: no preferred editor; opening fails with v1's own error.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EditorId, EnvironmentId } from "@goat/contracts";
import * as Cause from "effect/Cause";
import * as Schema from "effect/Schema";
import { AsyncResult } from "effect/reactivity";
import type { AtomCommandResult } from "@goat/client-runtime/state/runtime";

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

export function usePreferredEditor(_availableEditors: ReadonlyArray<EditorId>): readonly [EditorId | null, (editor: EditorId) => void] {
  return [null, () => {}];
}

export function useOpenInPreferredEditor(_environmentId: EnvironmentId | null, _availableEditors: readonly EditorId[], _projectRoot?: string) {
  return (targetPath: string): Promise<AtomCommandResult<void, PreferredEditorEnvironmentRequiredError>> =>
    Promise.resolve(
      AsyncResult.failure<void, PreferredEditorEnvironmentRequiredError>(
        Cause.fail(new PreferredEditorEnvironmentRequiredError({ targetPath })),
      ),
    );
}
