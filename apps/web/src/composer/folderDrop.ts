import { classifyLocalDropPath, isMacOsEphemeralDragTempPath, isSensitiveLocalFilePath } from "@goat2/client";
import { ATTACHMENT_FILE_MAX_BYTES } from "@goat2/contracts-rs";
import { webT } from "../i18n/index.ts";
import { getDesktopPathForFile } from "../desktop/useDesktopBridges.ts";
import { createMentionChipAttrs, type ComposerChipInsertion } from "./composerChipNodes.tsx";
import { toastManager } from "../components/ui/toast";
import type { ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { videoMimeType } from "@goat2/client/video-mime";

function isCompressibleImageDropFile(file: Pick<File, "name" | "type">): boolean {
  const mime = file.type.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  if (mime.startsWith("image/") && mime !== "image/svg+xml") return true;
  return /\.(?:png|jpe?g|gif|webp|heic|heif)$/i.test(file.name);
}

function isMediaDropFile(file: Pick<File, "name" | "type">): boolean {
  const mime = file.type.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  if (mime.startsWith("image/") || mime.startsWith("video/") || mime.startsWith("audio/")) {
    return true;
  }
  if (videoMimeType({ name: file.name, mimeType: mime }) !== null) return true;
  return /\.(?:png|jpe?g|gif|webp|heic|heif|svg|dng|mp3|wav|m4a|ogg|flac)$/i.test(file.name);
}

/**
 * GOAT 1 folderDrop.ts:53-59: an unavailable native path must not become a guessed name. A macOS
 * drag/paste temp folder (`TemporaryItems/NSIRD_*`) disappears after the transfer, so it never becomes a chip.
 */
export function droppedFolderChip(folder: File): ComposerChipInsertion | null {
  const path = getDesktopPathForFile(folder);
  if (path === null || isMacOsEphemeralDragTempPath(path)) return null;
  return { type: "composer-mention", attrs: createMentionChipAttrs(path, "directory") };
}

export function notifyFileAttachmentsUnavailable(reason?: string | null): void {
  toastManager.add({ type: "error", title: reason || webT("composer.attachmentsUnsupported") });
}

/**
 * Splits dropped or picked files into:
 * - zero-copy workspace `@` file mention chips (in `"drop"` mode for local non-media files strictly
 *   inside `workspaceCwd`),
 * - direct-path passthrough `@` file mention chips (in `"drop"` or `"picker"` mode for oversized
 *   local files `> ATTACHMENT_FILE_MAX_BYTES` with a safe, non-sensitive, non-ephemeral, non-UNC path),
 * - files that stay on the HTTP/draft upload path (`uploadFiles`).
 */
export function splitDroppedComposerFiles(input: {
  readonly files: ReadonlyArray<File>;
  readonly workspaceCwd?: string | null | undefined;
  readonly remote?: boolean | undefined;
  readonly mode?: "drop" | "picker" | undefined;
  readonly maxUploadBytes?: number | undefined;
  readonly resolveFilePath?: ((file: File) => string | null) | undefined;
}): {
  readonly workspaceChips: ComposerChipInsertion[];
  readonly passthroughChips: ComposerChipInsertion[];
  readonly uploadFiles: File[];
} {
  const resolvePath = input.resolveFilePath ?? getDesktopPathForFile;
  const mode = input.mode ?? "drop";
  const maxUploadBytes = input.maxUploadBytes ?? ATTACHMENT_FILE_MAX_BYTES;
  const workspaceChips: ComposerChipInsertion[] = [];
  const passthroughChips: ComposerChipInsertion[] = [];
  const uploadFiles: File[] = [];

  for (const file of input.files) {
    const filePath = resolvePath(file);
    const isCompressibleImage = isCompressibleImageDropFile(file);
    const decision = classifyLocalDropPath({
      filePath,
      workspaceCwd: input.workspaceCwd ?? null,
      isRemoteThread: input.remote === true,
      isDirectory: false,
      isMedia: isMediaDropFile(file),
      fileSizeBytes: file.size,
      maxUploadBytes,
      // Keep compressible raster images on the image compressor path (which shrinks >10 MB images).
      allowDirectPathPassthrough: !isCompressibleImage,
    });
    if (decision.kind === "direct_path_passthrough") {
      if (filePath !== null && !isSensitiveLocalFilePath(filePath)) {
        passthroughChips.push({
          type: "composer-mention",
          attrs: createMentionChipAttrs(decision.relativePath, "file"),
        });
      } else {
        uploadFiles.push(file);
      }
    } else if (mode === "drop" && decision.kind === "workspace_reference") {
      workspaceChips.push({
        type: "composer-mention",
        attrs: createMentionChipAttrs(decision.relativePath, "file"),
      });
    } else {
      uploadFiles.push(file);
    }
  }

  return { workspaceChips, passthroughChips, uploadFiles };
}

export function notifyDirectPathPassthrough(count: number): void {
  if (count <= 0) return;
  toastManager.add({
    type: "info",
    title: webT(
      count === 1
        ? "composer.attachmentDirectPathPassthroughOne"
        : "composer.attachmentDirectPathPassthroughOther",
      { count },
    ),
  });
}

export function addComposerFolders({
  folders,
  editor,
  remote,
}: {
  folders: ReadonlyArray<File>;
  editor: Pick<ComposerEditorHandle, "focusAtEnd" | "insertChips"> | null | undefined;
  remote?: boolean | undefined;
}): void {
  if (folders.length === 0) return;
  if (remote) {
    toastManager.add({ type: "error", title: webT("composer.foldersLocalOnly") });
    return;
  }
  for (const folder of folders) {
    const chip = droppedFolderChip(folder);
    if (!chip) {
      const path = getDesktopPathForFile(folder);
      toastManager.add({
        type: "error",
        title: webT("composer.folderPathFailed", { name: folder.name }),
        description: webT(path !== null && isMacOsEphemeralDragTempPath(path) ? "composer.folderEphemeralHint" : "composer.folderPathHint"),
      });
    } else if (!editor) {
      toastManager.add({
        type: "error",
        title: webT("composer.folderAddFailed"),
        description: webT("composer.folderBusy"),
      });
      return;
    } else {
      editor.focusAtEnd();
      editor.insertChips([chip]);
    }
  }
}
