// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/browser/openFileInPreview.ts @916b5cc. GOAT 2 has no preview browser: opening a file or URL in preview fails with v1's own BrowserPreviewUnavailableError (v1 then falls back to its other open paths). isBrowserPreviewFile and the error classes are v1's.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import * as Cause from "effect/Cause";
import * as Data from "effect/Data";
import { AsyncResult } from "effect/reactivity";
import type { AtomCommandResult } from "@goat/client-runtime/state/runtime";

export const isBrowserPreviewFile = (path: string): boolean =>
  /\.(?:html?|pdf)$/i.test(path.split(/[?#]/, 1)[0] ?? "");

export class BrowserPreviewUnavailableError extends Data.TaggedError(
  "BrowserPreviewUnavailableError",
)<{
  readonly message: string;
}> {}

export class BrowserSettingsReadError extends Data.TaggedError("BrowserSettingsReadError")<{
  readonly cause: unknown;
}> {
  override get message(): string {
    return "Saved browser settings could not be loaded.";
  }
}

const unavailable = (): Promise<AtomCommandResult<void, BrowserPreviewUnavailableError>> =>
  Promise.resolve(
    AsyncResult.failure<void, BrowserPreviewUnavailableError>(
      Cause.fail(new BrowserPreviewUnavailableError({ message: "GOAT 2 has no preview browser yet." })),
    ),
  );

export async function openFileInPreview(_input: object) {
  return unavailable();
}

export async function openUrlInPreview(_input: object) {
  return unavailable();
}
