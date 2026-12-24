import { ProjectReadFileError, type ProjectReadFileResult } from "@goat2/contracts";
import * as Schema from "effect/Schema";

import { toastManager } from "~/components/ui/toast";
import { writeTextToClipboard } from "~/hooks/useCopyToClipboard";
import "../../i18n/groups/fileView.ts";
import { webT } from "../../i18n/index.ts";

const isProjectReadFileError = Schema.is(ProjectReadFileError);

function fileBaseName(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, "");
  return trimmed.split(/[\\/]/).at(-1) || trimmed;
}

export type FileContentsRead =
  | { readonly _tag: "Success"; readonly value: ProjectReadFileResult }
  | { readonly _tag: "Failure"; readonly error: unknown };

/**
 * Why a read cannot be copied whole. A truncated read, a binary file and text the
 * server could only decode with replacement characters would all paste something
 * other than the file, so they are refused.
 */
function contentsCopyRefusal(read: FileContentsRead): string | null {
  if (read._tag === "Failure") {
    const { error } = read;
    if (!isProjectReadFileError(error)) return webT("fileView.copy.readFailed");
    if (error.failure === "binary_file") return webT("fileView.copy.binaryFile");
    if (error.failure === "unsupported_text_format") return webT("fileView.copy.encoding");
    // The contracts package writes this sentence when the host gave no message of its own.
    const { relativePath: path, cwd: root, message } = error;
    return path !== undefined && root !== undefined && message === `Failed to read workspace file '${path}' in '${root}'.`
      ? webT("fileView.copy.readFailedAt", { path, root })
      : message;
  }
  if (read.value.textFormat?.encoding === "unsupported") {
    return webT("fileView.copy.encoding");
  }
  if (read.value.truncated) return webT("fileView.copy.tooLarge");
  return null;
}

export async function copyFileContents(path: string, read: FileContentsRead): Promise<void> {
  const refusal = contentsCopyRefusal(read);
  if (refusal !== null || read._tag === "Failure") {
    toastManager.add({ type: "error", title: webT("fileView.copy.contentsRefused"), description: refusal });
    return;
  }
  try {
    if (!(await writeTextToClipboard(read.value.contents, "file contents"))) return;
    toastManager.add({
      type: "success",
      title: webT("fileView.copy.contentsCopied"),
      description: fileBaseName(path),
    });
  } catch (error) {
    toastManager.add({
      type: "error",
      title: webT("fileView.copy.contentsFailed"),
      description: error instanceof Error ? error.message : webT("forge.publish.errorFallback"),
    });
  }
}

export async function copyFileNames(paths: readonly string[]): Promise<void> {
  if (paths.length === 0) return;
  const text = paths.map(fileBaseName).join("\n");
  try {
    if (!(await writeTextToClipboard(text, "file name"))) return;
    toastManager.add({
      type: "success",
      title: paths.length === 1 ? webT("fileView.copy.nameCopiedOne") : webT("fileView.copy.nameCopiedOther", { count: paths.length }),
      description: text,
    });
  } catch (error) {
    toastManager.add({
      type: "error",
      title: webT("fileView.copy.nameFailed"),
      description: error instanceof Error ? error.message : webT("forge.publish.errorFallback"),
    });
  }
}
