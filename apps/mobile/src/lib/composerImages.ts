import {
  LEGACY_COMPOSER_PASTE_DIRECTORY,
  LEGACY_COMPOSER_PREVIEW_DIRECTORY,
} from "@goat2/contracts/legacyT3Names";
import {
  clampFileAttachmentUploadBytes,
  fileAttachmentTooLargeMessage,
} from "@goat2/client-runtime/state/attachments";
import {
  isProviderSendTurnSupportedImageMimeType,
  PROVIDER_SEND_TURN_MAX_ATTACHMENTS,
  PROVIDER_SEND_TURN_MAX_FILE_BYTES,
  PROVIDER_SEND_TURN_MAX_IMAGE_BYTES,
  type EnvironmentId,
  type PastedTextAttachmentSource,
  type UploadChatImageAttachment,
} from "@goat2/contracts";
import type { DocumentPickerResult } from "expo-document-picker";
import { estimateBase64ByteSize } from "./base64";
import {
  COMPOSER_ATTACHMENT_DIRECTORY,
  isComposerAttachmentFileRetained,
  resolveOwnedComposerAttachmentFileUri,
} from "./composerAttachmentFiles";
import { audioMimeType } from "@goat2/client/audio-mime";
import { imageMimeType } from "@goat2/client/image-mime";
import { videoMimeType } from "@goat2/client/video-mime";
import { discardRenderedImages, fitComposerImage, renderPhoto } from "./composerImageFit";
import { beginForegroundHandoff } from "./foreground-handoff";
import { uuidv4 } from "./uuid";
import { writeFileAtomically } from "./atomic-file";
import { loadClipboard, loadDocumentPicker, loadFileSystem, loadImagePicker } from "../native/lazyNativeModules";

export interface DraftComposerImageAttachment extends Omit<UploadChatImageAttachment, "dataUrl"> {
  readonly id: string;
  readonly previewUri: string;
  readonly fileUri?: string;
  readonly dataUrl?: string;
  readonly uploadedAttachmentId?: string;
  readonly uploadEnvironmentId?: EnvironmentId;
}

export interface DraftComposerFileAttachment {
  readonly id: string;
  readonly type: "file";
  readonly name: string;
  readonly mimeType: string;
  readonly sizeBytes: number;
  readonly fileUri: string;
  readonly source?: PastedTextAttachmentSource;
  readonly uploadedAttachmentId?: string;
  readonly uploadEnvironmentId?: EnvironmentId;
}

export async function createPastedTextComposerAttachment(input: {
  readonly text: string;
  readonly name: string;
  readonly maxBytes: number;
}): Promise<DraftComposerFileAttachment> {
  const bytes = new TextEncoder().encode(input.text).byteLength;
  if (bytes <= 0) {
    throw new Error("Clipboard is empty.");
  }
  if (bytes > input.maxBytes) {
    throw new Error(fileAttachmentTooLargeMessage(input.name, input.maxBytes));
  }

  const { Directory, File, Paths } = await loadFileSystem();
  const directory = new Directory(Paths.document, COMPOSER_ATTACHMENT_DIRECTORY);
  directory.create({ idempotent: true, intermediates: true });
  const file = new File(directory, `${uuidv4()}-${input.name}`);
  await writeFileAtomically(file, input.text);
  return {
    id: uuidv4(),
    type: "file",
    name: input.name,
    mimeType: "text/plain;charset=utf-8",
    sizeBytes: bytes,
    fileUri: file.uri,
    source: { _tag: "pasted-text" },
  };
}

export type DraftComposerAttachment = DraftComposerImageAttachment | DraftComposerFileAttachment;

/** Non-media attachments require chip references; missing references mean lost draft files. */
export function composerStripAttachments(
  attachments: ReadonlyArray<DraftComposerAttachment>,
  uploadFailed?: (attachment: DraftComposerAttachment) => boolean,
): ReadonlyArray<DraftComposerAttachment> {
  return attachments.filter(
    (attachment) =>
      attachment.type === "image" ||
      imageMimeType(attachment) !== null ||
      videoMimeType(attachment) !== null ||
      uploadFailed?.(attachment) === true,
  );
}

/** Promote legacy document-picked images only when their originals fit the image contract. */
export function isComposerImageAttachment(
  attachment: DraftComposerAttachment,
): attachment is DraftComposerImageAttachment {
  return (
    attachment.type === "image" ||
    (attachment.sizeBytes <= PROVIDER_SEND_TURN_MAX_IMAGE_BYTES &&
      imageMimeType(attachment) !== null)
  );
}

export type FileBackedComposerAttachment = DraftComposerAttachment & { readonly fileUri: string };

export function isFileBackedComposerAttachment(
  attachment: DraftComposerAttachment,
): attachment is FileBackedComposerAttachment {
  return attachment.fileUri !== undefined;
}

/** Inline library/clipboard images own no file; local ids cannot resolve server assets. */
export function composerAttachmentInlineUri(
  attachment: DraftComposerAttachment | undefined,
): string | undefined {
  if (attachment === undefined || isFileBackedComposerAttachment(attachment)) return undefined;
  return attachment.type === "image" ? (attachment.dataUrl ?? attachment.previewUri) : undefined;
}

const OWNED_PASTED_IMAGE_DIRECTORY = LEGACY_COMPOSER_PASTE_DIRECTORY;
const ATTACHMENT_COPY_CHUNK_BYTES = 64 * 1024;

/**
 * Cache folders where the photo and document pickers, the image manipulator and the attachment
 * strip's preview copies leave files nobody deleted: a phone measured 119 MB in ImagePicker and
 * 69 MB in ImageManipulator, some of it two weeks old.
 */
export const COMPOSER_TEMP_CACHE_DIRECTORIES: ReadonlyArray<string> = [
  "ImagePicker",
  "ImageManipulator",
  "DocumentPicker",
  LEGACY_COMPOSER_PREVIEW_DIRECTORY,
  LEGACY_COMPOSER_PASTE_DIRECTORY,
];
/** Temp files older than this are no longer part of any pick, paste or render in progress. */
export const COMPOSER_TEMP_FILE_MAX_AGE_MS = 24 * 60 * 60 * 1000;

/** File previews pickComposerImages handed out this launch; the stale sweep leaves them. */
const retainedPickedPreviewUris = new Set<string>();

/** Picks, pastes and camera imports running now. A picker copy can keep its source's old file time. */
let composerTempFileUsers = 0;
/** A stale sweep that found an import running; it runs once the last one finishes. */
let sweepAfterTempFileUse: (() => void) | null = null;

async function usingComposerTempFiles<T>(run: () => Promise<T>): Promise<T> {
  composerTempFileUsers += 1;
  try {
    return await run();
  } finally {
    composerTempFileUsers -= 1;
    const deferredSweep = composerTempFileUsers === 0 ? sweepAfterTempFileUse : null;
    if (deferredSweep !== null) {
      sweepAfterTempFileUse = null;
      deferredSweep();
    }
  }
}

function comparableFilePath(uri: string): string {
  let path = uri.replace(/^file:\/\//, "");
  try {
    path = decodeURI(path);
  } catch {
    // Keep the raw path; it is only compared.
  }
  // iOS reports the same container under /var and /private/var.
  return path.replace(/^\/private\//, "/");
}

/** True for a file inside one of COMPOSER_TEMP_CACHE_DIRECTORIES of the app cache at cacheUri. */
export function isComposerTempCacheFileUri(uri: string, cacheUri: string): boolean {
  if (!uri.startsWith("file:")) return false;
  const root = comparableFilePath(cacheUri).replace(/\/?$/, "/");
  const path = comparableFilePath(uri);
  if (!path.startsWith(root)) return false;
  const segments = path.slice(root.length).split("/");
  return (
    segments.length >= 2 &&
    !segments.includes("..") &&
    COMPOSER_TEMP_CACHE_DIRECTORIES.includes(segments[0] ?? "")
  );
}

/**
 * Deletes the copies a picker made in the app cache once their bytes are attached, copied or
 * refused. A URI outside the picker cache folders (a person's file, a document) is left alone.
 */
async function deletePickerCopies(uris: ReadonlyArray<string | null | undefined>): Promise<void> {
  const candidates = [...new Set(uris.filter((uri): uri is string => typeof uri === "string"))];
  if (candidates.length === 0) return;
  try {
    const { File, Paths } = await loadFileSystem();
    const cacheUri = (Paths.cache as { readonly uri?: string } | undefined)?.uri;
    if (cacheUri === undefined) return;
    for (const uri of candidates) {
      if (!isComposerTempCacheFileUri(uri, cacheUri)) continue;
      try {
        const file = new File(uri);
        if (file.exists) file.delete();
      } catch (error) {
        console.warn("[composer-images] could not remove a picker copy", error);
      }
    }
  } catch (error) {
    console.warn("[composer-images] could not remove picker copies", error);
  }
}

export interface ComposerTempSweep {
  readonly deletedFiles: number;
  readonly deletedBytes: number;
  /** True when an import was running; the sweep then runs after it instead. */
  readonly deferred: boolean;
}

/**
 * Deletes picker, manipulator and preview copies older than maxAgeMs from the app cache, the ones an
 * earlier launch left when it was killed mid-pick or kept for a preview. Draft attachments live in
 * the documents folder and are never touched; previews handed out this launch are kept. A file's
 * age counts from the later of its creation and modification, and while any pick, paste or camera
 * import runs the sweep waits for it.
 */
export async function sweepStaleComposerTempFiles(options?: {
  readonly now?: number;
  readonly maxAgeMs?: number;
}): Promise<ComposerTempSweep> {
  const { Directory, File, Paths } = await loadFileSystem();
  if (composerTempFileUsers > 0) {
    sweepAfterTempFileUse = () => {
      void sweepStaleComposerTempFiles({ maxAgeMs: options?.maxAgeMs }).catch((error: unknown) => {
        console.warn("[composer-images] could not sweep stale temp files", error);
      });
    };
    return { deletedFiles: 0, deletedBytes: 0, deferred: true };
  }
  const now = options?.now ?? Date.now();
  const maxAgeMs = options?.maxAgeMs ?? COMPOSER_TEMP_FILE_MAX_AGE_MS;
  let deletedFiles = 0;
  let deletedBytes = 0;
  const sweep = (directory: InstanceType<typeof Directory>, depth: number): void => {
    let entries: ReturnType<typeof directory.list>;
    try {
      entries = directory.list();
    } catch {
      return;
    }
    for (const entry of entries) {
      if (entry instanceof File) {
        if (retainedPickedPreviewUris.has(entry.uri)) continue;
        const times = [entry.modificationTime, entry.creationTime].filter(
          (time): time is number => typeof time === "number",
        );
        if (times.length === 0 || now - Math.max(...times) <= maxAgeMs) continue;
        const bytes = typeof entry.size === "number" ? entry.size : 0;
        try {
          entry.delete();
          deletedFiles += 1;
          deletedBytes += bytes;
        } catch (error) {
          console.warn("[composer-images] could not remove a stale temp file", error);
        }
      } else if (entry instanceof Directory && depth < 2) {
        sweep(entry, depth + 1);
        try {
          if (entry.list().length === 0) entry.delete();
        } catch {
          // An emptied folder that stays costs nothing.
        }
      }
    }
  };
  for (const name of COMPOSER_TEMP_CACHE_DIRECTORIES) {
    const directory = new Directory(Paths.cache, name);
    if (directory.exists === false) continue;
    sweep(directory, 0);
  }
  return { deletedFiles, deletedBytes, deferred: false };
}

export async function persistComposerAttachmentFile(
  uri: string,
  name: string,
  maxBytes?: number,
): Promise<string> {
  const { Directory, File, FileMode, Paths } = await loadFileSystem();
  const directory = new Directory(Paths.document, COMPOSER_ATTACHMENT_DIRECTORY);
  directory.create({ idempotent: true, intermediates: true });
  // Android's java.net.URI rejects characters expo-file-system leaves unencoded, such as `[` and `]`.
  const safeName = name.replace(/[^\w. -]/g, "-") || "file";
  const prefix = `${uuidv4()}-`;
  const destination = new File(directory, prefix + safeName.slice(-(255 - prefix.length)));
  const source = new File(uri);
  const sourceSize = source.size;
  if (
    maxBytes !== undefined &&
    (sourceSize === null || (sourceSize === 0 && uri.startsWith("content:")))
  ) {
    destination.create();
    try {
      const reader = source.open(FileMode.ReadOnly);
      try {
        const writer = destination.open(FileMode.WriteOnly);
        try {
          let copiedBytes = 0;
          while (true) {
            const chunk = await reader.readBytes(
              Math.min(ATTACHMENT_COPY_CHUNK_BYTES, maxBytes - copiedBytes + 1),
            );
            if (chunk.byteLength === 0) {
              break;
            }
            copiedBytes += chunk.byteLength;
            if (copiedBytes > maxBytes) {
              throw new Error(fileAttachmentTooLargeMessage(name, maxBytes));
            }
            await writer.writeBytes(chunk);
          }
        } finally {
          writer.close();
        }
      } finally {
        reader.close();
      }
    } catch (error) {
      if (destination.exists) {
        destination.delete();
      }
      throw error;
    }
    return destination.uri;
  }

  if (maxBytes !== undefined && sourceSize !== null && sourceSize > maxBytes) {
    throw new Error(fileAttachmentTooLargeMessage(name, maxBytes));
  }
  try {
    await source.copy(destination);
  } catch (error) {
    // Failed copies may leave untracked partial files; delete before surfacing failure.
    try {
      if (destination.exists) {
        destination.delete();
      }
    } catch (cleanupError) {
      console.warn("[composer-attachments] could not remove a partial copy", cleanupError);
    }
    throw error;
  }
  // Android content streams may exceed reported size; validate the persisted copy.
  const copiedSize = destination.size;
  if (maxBytes !== undefined && copiedSize !== null && copiedSize > maxBytes) {
    try {
      if (destination.exists) {
        destination.delete();
      }
    } catch (cleanupError) {
      console.warn("[composer-attachments] could not remove an oversized copy", cleanupError);
    }
    throw new Error(fileAttachmentTooLargeMessage(name, maxBytes));
  }
  return destination.uri;
}

export async function removePersistedComposerAttachmentFile(uri: string): Promise<void> {
  try {
    const { File, Paths } = await loadFileSystem();
    const ownedUri = resolveOwnedComposerAttachmentFileUri(uri, Paths.document.uri);
    if (ownedUri === null || isComposerAttachmentFileRetained(ownedUri)) {
      return;
    }
    const file = new File(ownedUri);
    if (file.exists) {
      file.delete();
    }
  } catch (error) {
    console.warn("[composer-attachments] could not remove local file", error);
  }
}

export async function createComposerFileAttachment(input: {
  readonly uri: string;
  readonly name: string;
  readonly mimeType: string;
  readonly sizeBytes: number | null;
  readonly maxBytes: number;
}): Promise<DraftComposerFileAttachment> {
  if (input.sizeBytes !== null && input.sizeBytes > input.maxBytes) {
    throw new Error(fileAttachmentTooLargeMessage(input.name, input.maxBytes));
  }
  const { File } = await loadFileSystem();
  const fileUri = await persistComposerAttachmentFile(input.uri, input.name, input.maxBytes);
  try {
    const sizeBytes = new File(fileUri).size ?? input.sizeBytes ?? 0;
    if (sizeBytes <= 0) {
      throw new Error(`'${input.name}' is empty or could not be read.`);
    }
    if (sizeBytes > input.maxBytes) {
      throw new Error(fileAttachmentTooLargeMessage(input.name, input.maxBytes));
    }
    return {
      id: uuidv4(),
      type: "file",
      name: input.name,
      mimeType: input.mimeType,
      sizeBytes,
      fileUri,
    };
  } catch (error) {
    await removePersistedComposerAttachmentFile(fileUri);
    throw error;
  }
}

export function resolvePickedFileMimeType(
  name: string,
  rawMimeType?: string | null,
): string {
  const trimmed = rawMimeType?.trim() ?? "";
  // iOS document pickers can report Apple UTIs (e.g. `public.mpeg-4`) instead of MIME types;
  // strip non-MIME identifiers only when probing for video so extension inference still runs.
  const probeMime = trimmed.includes("/") ? trimmed : "";
  const normalizedVideo = videoMimeType({ name, mimeType: probeMime });
  if (normalizedVideo !== null) {
    if (normalizedVideo === "video/x-m4v") return "video/mp4";
    if (normalizedVideo === "video/mov") return "video/quicktime";
    if (normalizedVideo === "video/avi") return "video/x-msvideo";
    return normalizedVideo;
  }
  const normalizedAudio = audioMimeType({ name, mimeType: probeMime });
  if (normalizedAudio !== null) {
    return normalizedAudio;
  }
  return trimmed.length > 0 ? trimmed : "application/octet-stream";
}

async function pickComposerFilesNow(input: {
  readonly existingCount: number;
  readonly maxBytes?: number;
}): Promise<{
  readonly files: ReadonlyArray<DraftComposerAttachment>;
  readonly error: string | null;
}> {
  const remainingSlots = PROVIDER_SEND_TURN_MAX_ATTACHMENTS - input.existingCount;
  if (remainingSlots <= 0) {
    return {
      files: [],
      error: `You can attach up to ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS} files per message.`,
    };
  }

  const { getDocumentAsync } = await loadDocumentPicker();
  const endHandoff = beginForegroundHandoff();
  let result: DocumentPickerResult;
  try {
    // Import a readable cache copy because FileSystem may not read provider URIs directly.
    result = await getDocumentAsync({ multiple: true, copyToCacheDirectory: true });
  } catch (cause) {
    return {
      files: [],
      error: cause instanceof Error ? cause.message : "Could not open the file picker.",
    };
  } finally {
    endHandoff();
  }
  if (result.canceled) {
    return { files: [], error: null };
  }

  const maxBytes = clampFileAttachmentUploadBytes(
    input.maxBytes ?? PROVIDER_SEND_TURN_MAX_FILE_BYTES,
  );
  const attachments: DraftComposerAttachment[] = [];
  let error: string | null = null;
  let exceededAttachmentLimit = false;
  let processed = 0;
  for (const file of result.assets) {
    if (attachments.length >= remainingSlots) {
      exceededAttachmentLimit = true;
      break;
    }
    processed += 1;
    // SAF can return blank display names, but the wire contract rejects them; fill before persisting.
    const name = file.name.trim().length > 0 ? file.name : "file";
    let renderedUri: string | null = null;
    try {
      const mimeType = imageMimeType({ name, mimeType: file.mimeType ?? "" });
      const resolvedMimeType = resolvePickedFileMimeType(name, file.mimeType);
      const attachment = await createComposerFileAttachment({
        uri: file.uri,
        name,
        mimeType: resolvedMimeType,
        sizeBytes: file.size ?? null,
        maxBytes:
          mimeType === null ? maxBytes : Math.max(maxBytes, PROVIDER_SEND_TURN_MAX_IMAGE_BYTES),
      });
      if (mimeType === null || attachment.sizeBytes > PROVIDER_SEND_TURN_MAX_IMAGE_BYTES) {
        attachments.push(attachment);
        continue;
      }
      try {
        const candidate = await fitComposerImage({
          uri: attachment.fileUri,
          mimeType,
        });
        renderedUri = candidate?.uri ?? null;
        const fitted =
          candidate !== null &&
          candidate.sizeBytes > 0 &&
          candidate.sizeBytes <= PROVIDER_SEND_TURN_MAX_IMAGE_BYTES
            ? candidate
            : null;
        let finalFileUri = attachment.fileUri;
        let sizeBytes = attachment.sizeBytes;
        if (fitted !== null) {
          finalFileUri = await persistComposerAttachmentFile(
            fitted.uri,
            name,
            PROVIDER_SEND_TURN_MAX_IMAGE_BYTES,
          );
          sizeBytes = fitted.sizeBytes;
          if (finalFileUri !== attachment.fileUri) {
            await removePersistedComposerAttachmentFile(attachment.fileUri);
          }
        }
        if (sizeBytes <= 0 || sizeBytes > PROVIDER_SEND_TURN_MAX_IMAGE_BYTES) {
          await removePersistedComposerAttachmentFile(finalFileUri);
          throw new Error(`'${name}' exceeds the 10 MB attachment limit.`);
        }
        attachments.push({
          id: attachment.id,
          type: "image",
          name,
          mimeType,
          sizeBytes,
          fileUri: finalFileUri,
          previewUri: finalFileUri,
        });
      } catch (cause) {
        await removePersistedComposerAttachmentFile(attachment.fileUri);
        throw cause;
      }
    } catch (cause) {
      error = cause instanceof Error ? cause.message : `Could not read '${name}'.`;
    } finally {
      // The picker's cache copy was persisted or refused; either way it is no longer read.
      await discardRenderedImages([renderedUri]);
      await deletePickerCopies([file.uri]);
    }
  }
  await deletePickerCopies(result.assets.slice(processed).map((file) => file.uri));
  if (exceededAttachmentLimit) {
    error = `You can attach up to ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS} files per message.`;
  }
  return { files: attachments, error };
}

async function loadPhotoPicker() {
  try {
    return await loadImagePicker();
  } catch (error) {
    throw new Error("The photo library is unavailable right now.", { cause: error });
  }
}

/** Re-renders a photo to a bounded, upright JPEG file, the form HEIC and oversized picks take. */
async function renderComposerPhoto(uri: string, name: string) {
  const rendered = await renderPhoto(uri);
  return {
    uri: rendered.uri,
    sizeBytes: rendered.sizeBytes,
    mimeType: "image/jpeg",
    name: /\.jpe?g$/i.test(name) ? name : `${name.replace(/\.[^.]+$/, "")}.jpg`,
  };
}

/** Validates image size and creates a file-backed image attachment (no base64 copy in JS heap). */
function composerImageFileAttachment(
  sourceName: string,
  image: {
    readonly fileUri: string;
    readonly previewUri: string;
    readonly sizeBytes: number;
    readonly mimeType: string;
    readonly name: string;
  },
): DraftComposerImageAttachment | string {
  if (image.sizeBytes <= 0 || image.sizeBytes > PROVIDER_SEND_TURN_MAX_IMAGE_BYTES) {
    return `'${sourceName}' exceeds the 10 MB attachment limit.`;
  }
  return {
    id: uuidv4(),
    type: "image",
    name: image.name,
    mimeType: image.mimeType,
    sizeBytes: image.sizeBytes,
    fileUri: image.fileUri,
    previewUri: image.previewUri,
  };
}

async function persistBase64ComposerAttachmentFile(
  base64: string,
  name: string,
): Promise<string> {
  const { Directory, File, Paths } = await loadFileSystem();
  const directory = new Directory(Paths.document, COMPOSER_ATTACHMENT_DIRECTORY);
  directory.create({ idempotent: true, intermediates: true });
  const safeName = name.replace(/[^\w. -]/g, "-") || "file";
  const prefix = `${uuidv4()}-`;
  const destination = new File(directory, prefix + safeName.slice(-(255 - prefix.length)));
  try {
    destination.create();
    await destination.write(base64, { encoding: "base64" });
    return destination.uri;
  } catch (error) {
    try {
      if (destination.exists) destination.delete();
    } catch (cleanupError) {
      console.warn("[composer-attachments] could not remove a partial pasted image", cleanupError);
    }
    throw error;
  }
}

/**
 * Why the camera did not open: access refused for good (only Settings can grant it), access
 * refused this once (the next tap asks again), or no camera this app can open.
 */
export type ComposerCameraRefusal =
  | "permission-denied"
  | "permission-dismissed"
  | "camera-unavailable";

export interface ComposerCameraCaptureResult {
  readonly attachments: ReadonlyArray<DraftComposerImageAttachment>;
  readonly error: string | null;
  readonly refusal: ComposerCameraRefusal | null;
}

/** The thread draft a camera shot belongs to, kept across an Android process death. */
export interface ComposerCameraTarget {
  readonly draftKey: string;
  readonly appendReference: boolean;
}

// Android rejects the launch when no installed app handles the capture intent.
const CAMERA_UNAVAILABLE_ERROR_CODES = new Set(["ERR_MISSING_ACTIVITY_TO_HANDLE_INTENT"]);
// Access withdrawn or refused inside the native launch (iOS camera; Android camera, or storage on API 24-28).
const CAMERA_PERMISSION_ERROR_CODES = new Set([
  "ERR_MISSING_CAMERA_PERMISSION",
  "ERR_USER_REJECTED_PERMISSIONS",
]);
const PENDING_CAPTURE_FILE = "composer-camera-pending.json";

type ImagePickerModule = Awaited<ReturnType<typeof loadPhotoPicker>>;
type CameraPickerResult = Awaited<ReturnType<ImagePickerModule["launchCameraAsync"]>>;

async function pendingCaptureFile() {
  const { File, Paths } = await loadFileSystem();
  return new File(Paths.document, PENDING_CAPTURE_FILE);
}

async function rememberPendingCapture(target: ComposerCameraTarget | null): Promise<void> {
  try {
    (await pendingCaptureFile()).write(JSON.stringify({ target }));
  } catch (error) {
    console.warn("[composer-images] could not remember the camera's draft", error);
  }
}

async function forgetPendingCapture(): Promise<void> {
  try {
    const file = await pendingCaptureFile();
    if (file.exists) file.delete();
  } catch (error) {
    console.warn("[composer-images] could not forget the camera's draft", error);
  }
}

function isPickedResult(
  result: Awaited<ReturnType<ImagePickerModule["getPendingResultAsync"]>>,
): result is CameraPickerResult {
  return result !== null && !("code" in result);
}

/**
 * Android may destroy the activity while the camera is in front. The native result then goes only
 * to getPendingResultAsync and the launch promise never settles, so each return to the foreground
 * also asks for a pending result.
 */
async function awaitCameraResult(
  imagePicker: ImagePickerModule,
  launch: Promise<CameraPickerResult>,
  platformOS: string,
): Promise<CameraPickerResult> {
  if (platformOS !== "android") return launch;
  const { AppState } = await import("./reactNativeRuntime");
  return new Promise((resolve, reject) => {
    let settled = false;
    const subscription = AppState.addEventListener("change", (state) => {
      if (state !== "active") return;
      imagePicker.getPendingResultAsync().then(
        (pending) => {
          if (isPickedResult(pending) && !pending.canceled) finish(() => resolve(pending));
        },
        (error: unknown) => console.warn("[composer-images] could not read a pending capture", error),
      );
    });
    function finish(settle: () => void) {
      if (settled) return;
      settled = true;
      subscription.remove();
      settle();
    }
    launch.then(
      (result) => finish(() => resolve(result)),
      (error: unknown) => finish(() => reject(error)),
    );
  });
}

/**
 * Renders a camera shot to an upright JPEG under the image limit, persists it to the owned
 * composer attachments folder without reading base64 into JS, and deletes the camera's file and
 * the temporary manipulator render.
 */
async function attachCameraShot(asset: {
  readonly uri: string;
  readonly fileName?: string | null;
}): Promise<{ attachment: DraftComposerImageAttachment | null; error: string | null }> {
  const name = asset.fileName?.trim() || "photo.jpg";
  let renderedUri: string | null = null;
  try {
    // Always render, even an under-limit JPEG: it applies EXIF orientation and drops location data.
    let image: Awaited<ReturnType<typeof renderComposerPhoto>>;
    try {
      image = await renderComposerPhoto(asset.uri, name);
    } catch {
      return { attachment: null, error: `Failed to read '${name}'.` };
    }
    renderedUri = image.uri;
    if (image.sizeBytes <= 0 || image.sizeBytes > PROVIDER_SEND_TURN_MAX_IMAGE_BYTES) {
      return { attachment: null, error: `'${name}' exceeds the 10 MB attachment limit.` };
    }
    let fileUri: string;
    try {
      fileUri = await persistComposerAttachmentFile(
        image.uri,
        image.name,
        PROVIDER_SEND_TURN_MAX_IMAGE_BYTES,
      );
    } catch {
      return { attachment: null, error: `Failed to read '${name}'.` };
    }
    const attachment = composerImageFileAttachment(name, {
      fileUri,
      previewUri: fileUri,
      sizeBytes: image.sizeBytes,
      mimeType: image.mimeType,
      name: image.name,
    });
    if (typeof attachment === "string") {
      await removePersistedComposerAttachmentFile(fileUri);
      return { attachment: null, error: attachment };
    }
    return { attachment, error: null };
  } finally {
    const { File } = await loadFileSystem();
    for (const uri of renderedUri === null ? [asset.uri] : [asset.uri, renderedUri]) {
      try {
        const file = new File(uri);
        if (file.exists) file.delete();
      } catch (error) {
        console.warn("[composer-images] could not remove a camera file", error);
      }
    }
  }
}

/**
 * Takes one photo with the device camera for the message being written. `target` names the thread
 * draft a shot recovered after an Android process death goes to (recoverPendingComposerCameraPhoto).
 * Never rejects: the result carries any failure, since the + menu calls this from a native callback.
 */
async function captureComposerPhotoNow(input: {
  readonly existingCount: number;
  readonly target?: ComposerCameraTarget | null;
}): Promise<ComposerCameraCaptureResult> {
  if (PROVIDER_SEND_TURN_MAX_ATTACHMENTS - input.existingCount <= 0) {
    return {
      attachments: [],
      error: `You can attach up to ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS} attachments per message.`,
      refusal: null,
    };
  }
  try {
    const { Platform } = await import("./reactNativeRuntime");
    return Platform.OS === "ios"
      ? await captureIosComposerPhoto()
      : await captureComposerPhotoWithImagePicker(Platform.OS, input.target ?? null);
  } catch (error) {
    return {
      attachments: [],
      error: error instanceof Error && error.message ? error.message : "Could not take photo.",
      refusal: null,
    };
  }
}

/**
 * iOS opens the camera through GOAT's presenter (GoatCameraCaptureModule.swift): it checks the
 * device has a camera before choosing it, asks for access itself and keeps the app's screen in the
 * window while the camera is up. expo-image-picker presented it full screen, and the composer's
 * Take Photo closed the TestFlight app (builds 29947809 and 29950872).
 */
async function captureIosComposerPhoto(): Promise<ComposerCameraCaptureResult> {
  const { captureIosCameraPhoto } = await import("../native/GoatCameraCapture");
  // The camera covers the app; guard against deferred restarts mid-capture.
  const endHandoff = beginForegroundHandoff();
  let outcome: Awaited<ReturnType<typeof captureIosCameraPhoto>>;
  try {
    outcome = await captureIosCameraPhoto();
  } finally {
    endHandoff();
  }
  switch (outcome.status) {
    case "captured": {
      const shot = await attachCameraShot({ uri: outcome.uri, fileName: null });
      return {
        attachments: shot.attachment ? [shot.attachment] : [],
        error: shot.error,
        refusal: null,
      };
    }
    case "denied":
      return { attachments: [], error: null, refusal: "permission-denied" };
    case "unavailable":
      return { attachments: [], error: null, refusal: "camera-unavailable" };
    case "failed":
      return { attachments: [], error: outcome.message, refusal: null };
    // A second tap while the camera is opening, or the person closed it: nothing to say.
    case "canceled":
    case "busy":
      return { attachments: [], error: null, refusal: null };
  }
}

/** The Android camera through expo-image-picker, with recovery after a process death. */
async function captureComposerPhotoWithImagePicker(
  platformOS: string,
  target: ComposerCameraTarget | null,
): Promise<ComposerCameraCaptureResult> {
  let imagePicker: ImagePickerModule;
  try {
    imagePicker = await loadPhotoPicker();
  } catch {
    return { attachments: [], error: null, refusal: "camera-unavailable" };
  }

  let permission: Awaited<ReturnType<ImagePickerModule["requestCameraPermissionsAsync"]>>;
  try {
    permission = await imagePicker.requestCameraPermissionsAsync();
  } catch (error) {
    return {
      attachments: [],
      error: error instanceof Error ? error.message : "Could not ask for camera access.",
      refusal: null,
    };
  }
  if (!permission.granted) {
    return {
      attachments: [],
      error: null,
      refusal: permission.canAskAgain ? "permission-dismissed" : "permission-denied",
    };
  }

  if (platformOS === "android") await rememberPendingCapture(target);
  // The camera sends the app to the background; guard against deferred restarts mid-capture.
  const endHandoff = beginForegroundHandoff();
  let result: CameraPickerResult;
  try {
    result = await awaitCameraResult(
      imagePicker,
      imagePicker.launchCameraAsync({
        mediaTypes: ["images"],
        allowsEditing: false,
        base64: false,
        exif: false,
        quality: 1,
      }),
      platformOS,
    );
  } catch (error) {
    const code = (error as { readonly code?: unknown } | null)?.code;
    if (typeof code === "string" && CAMERA_UNAVAILABLE_ERROR_CODES.has(code)) {
      return { attachments: [], error: null, refusal: "camera-unavailable" };
    }
    if (typeof code === "string" && CAMERA_PERMISSION_ERROR_CODES.has(code)) {
      return { attachments: [], error: null, refusal: "permission-denied" };
    }
    return {
      attachments: [],
      error: error instanceof Error ? error.message : "Could not open the camera.",
      refusal: null,
    };
  } finally {
    endHandoff();
    if (platformOS === "android") await forgetPendingCapture();
  }
  const asset = result.canceled ? undefined : result.assets[0];
  if (asset === undefined) {
    return { attachments: [], error: null, refusal: null };
  }
  const shot = await attachCameraShot(asset);
  return {
    attachments: shot.attachment ? [shot.attachment] : [],
    error: shot.error,
    refusal: null,
  };
}

/**
 * After Android killed the app while its camera was open, takes the shot the camera finished and
 * the thread draft it was taken for. A shot whose draft is unknown is deleted; null when none.
 */
async function takePendingComposerCameraPhotoNow(): Promise<{
  readonly target: ComposerCameraTarget;
  readonly attachments: ReadonlyArray<DraftComposerImageAttachment>;
  readonly error: string | null;
} | null> {
  const { Platform } = await import("./reactNativeRuntime");
  if (Platform.OS !== "android") return null;
  let target: ComposerCameraTarget | null;
  try {
    const file = await pendingCaptureFile();
    if (!file.exists) return null;
    const saved: { readonly target?: ComposerCameraTarget | null } = JSON.parse(await file.text());
    target = saved.target ?? null;
  } catch {
    target = null;
  } finally {
    await forgetPendingCapture();
  }
  const imagePicker = await loadPhotoPicker();
  const pending = await imagePicker.getPendingResultAsync();
  const asset = isPickedResult(pending) && !pending.canceled ? pending.assets[0] : undefined;
  if (asset === undefined) return null;
  if (target === null) {
    await removeCameraFile(asset.uri);
    return null;
  }
  const shot = await attachCameraShot(asset);
  return { target, attachments: shot.attachment ? [shot.attachment] : [], error: shot.error };
}

async function removeCameraFile(uri: string): Promise<void> {
  try {
    const { File } = await loadFileSystem();
    const file = new File(uri);
    if (file.exists) file.delete();
  } catch (error) {
    console.warn("[composer-images] could not remove a camera file", error);
  }
}

async function loadPasteClipboard() {
  try {
    return await loadClipboard();
  } catch (error) {
    throw new Error("Clipboard paste is unavailable right now.", { cause: error });
  }
}

/**
 * Library photos whose previewUri stays a readable file, for callers that read the picked bytes
 * from it (the media studio). The stale temp sweep removes those files after a day.
 */
export async function pickComposerImages(input: { readonly existingCount: number }): Promise<{
  readonly images: ReadonlyArray<DraftComposerImageAttachment>;
  readonly error: string | null;
}> {
  const result = await usingComposerTempFiles(() => pickLibraryMedia(input, { keepPreviewFiles: true }));
  return {
    images: result.attachments.filter((attachment) => attachment.type === "image"),
    error: result.error,
  };
}

/**
 * Library photos for an attachment that a draft keeps (review comments). Each photo is copied into
 * the composer attachment folder, so the stale temp sweep never removes a draft's only copy; the
 * caller retains and releases those files like pasted images.
 */
export async function pickComposerDraftImages(input: { readonly existingCount: number }): Promise<{
  readonly images: ReadonlyArray<DraftComposerImageAttachment>;
  readonly error: string | null;
}> {
  // Without maxVideoBytes the library offers photos only.
  const result = await usingComposerTempFiles(() =>
    pickLibraryMedia({ existingCount: input.existingCount }, { keepPreviewFiles: false }),
  );
  return {
    images: result.attachments.filter((attachment) => attachment.type === "image"),
    error: result.error,
  };
}

/**
 * Photos and videos from the library for a message. Photos preview from their bytes, like a camera
 * shot, so the picker's cache copies and every render are deleted once read.
 */
export async function pickComposerMedia(input: {
  readonly existingCount: number;
  readonly maxVideoBytes?: number;
}): Promise<{
  readonly attachments: ReadonlyArray<DraftComposerAttachment>;
  readonly error: string | null;
}> {
  return usingComposerTempFiles(() => pickLibraryMedia(input, { keepPreviewFiles: false }));
}

async function pickLibraryMedia(
  input: { readonly existingCount: number; readonly maxVideoBytes?: number },
  options: { readonly keepPreviewFiles: boolean },
): Promise<{
  readonly attachments: ReadonlyArray<DraftComposerAttachment>;
  readonly error: string | null;
}> {
  const remainingSlots = PROVIDER_SEND_TURN_MAX_ATTACHMENTS - input.existingCount;
  if (remainingSlots <= 0) {
    return {
      attachments: [],
      error: `You can attach up to ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS} attachments per message.`,
    };
  }

  let imagePicker: Awaited<ReturnType<typeof loadPhotoPicker>>;
  try {
    imagePicker = await loadPhotoPicker();
  } catch (error) {
    return {
      attachments: [],
      error: error instanceof Error ? error.message : "The photo library is unavailable right now.",
    };
  }

  // Android pickers report background state; guard against deferred restarts mid-pick.
  const endHandoff = beginForegroundHandoff();
  let result: Awaited<ReturnType<typeof imagePicker.launchImageLibraryAsync>>;
  try {
    result = await imagePicker.launchImageLibraryAsync({
      mediaTypes: input.maxVideoBytes === undefined ? ["images"] : ["images", "videos"],
      allowsMultipleSelection: true,
      selectionLimit: remainingSlots,
      // Base64 makes iOS decode all full-size photos and stalls JS with large strings; read bytes only as needed.
      base64: false,
      quality: 1,
      shouldDownloadFromNetwork: true,
    });
  } catch (error) {
    return {
      attachments: [],
      error: error instanceof Error ? error.message : "Could not open the photo library.",
    };
  } finally {
    endHandoff();
  }

  if (result.canceled) {
    return {
      attachments: [],
      error: null,
    };
  }

  const attachments: DraftComposerAttachment[] = [];
  let error: string | null = null;
  let processed = 0;

  for (const asset of result.assets) {
    if (attachments.length >= remainingSlots) {
      error = `You can attach up to ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS} attachments per message.`;
      break;
    }
    processed += 1;
    const renderedUris: string[] = [];
    let keptPreviewUri: string | null = null;
    try {
      const mimeType = asset.mimeType?.toLowerCase();
      if (asset.type === "video" || mimeType?.startsWith("video/")) {
        if (input.maxVideoBytes === undefined) {
          error = "Video attachments are unavailable here.";
          continue;
        }
        try {
          const { File } = await loadFileSystem();
          const file = new File(asset.uri);
          const videoName = asset.fileName?.trim() || file.name || "video";
          // The attachment owns a copy in the documents folder, so the picker's copy goes below.
          attachments.push(
            await createComposerFileAttachment({
              uri: asset.uri,
              name: videoName,
              mimeType: resolvePickedFileMimeType(videoName, mimeType || file.type),
              sizeBytes: asset.fileSize ?? null,
              maxBytes: clampFileAttachmentUploadBytes(input.maxVideoBytes),
            }),
          );
        } catch (cause) {
          error =
            cause instanceof Error ? cause.message : `Could not read '${asset.fileName ?? "video"}'.`;
        }
        continue;
      }
      if (asset.type !== "image" && !mimeType?.startsWith("image/")) {
        error = `Unsupported file type for '${asset.fileName ?? "image"}'.`;
        continue;
      }

      const name = asset.fileName?.trim() || "image";
      // Android content streams can exceed their reported size; measure the file before loading bytes into JS.
      let sourceBytes: number | null = null;
      try {
        const { File } = await loadFileSystem();
        sourceBytes = new File(asset.uri).size;
      } catch {
        sourceBytes = null;
      }
      // Pass through supported, under-cap originals unchanged to preserve transparency and animation.
      const originalMimeType =
        mimeType !== undefined &&
        isProviderSendTurnSupportedImageMimeType(mimeType) &&
        sourceBytes !== null &&
        sourceBytes > 0 &&
        sourceBytes <= PROVIDER_SEND_TURN_MAX_IMAGE_BYTES
          ? mimeType
          : null;

      let image: { uri: string; sizeBytes: number; mimeType: string; name: string };
      try {
        if (originalMimeType !== null) {
          const { File } = await loadFileSystem();
          if (!new File(asset.uri).exists) {
            throw new Error("missing file");
          }
          const fitted = await fitComposerImage({
            uri: asset.uri,
            mimeType: originalMimeType,
          });
          if (fitted !== null) renderedUris.push(fitted.uri);
          image = {
            uri: fitted?.uri ?? asset.uri,
            sizeBytes: fitted?.sizeBytes ?? sourceBytes!,
            mimeType: originalMimeType,
            name,
          };
        } else {
          image = await renderComposerPhoto(asset.uri, name);
          renderedUris.push(image.uri);
        }
      } catch {
        error = `Failed to read '${name}'.`;
        continue;
      }

      if (image.sizeBytes <= 0 || image.sizeBytes > PROVIDER_SEND_TURN_MAX_IMAGE_BYTES) {
        error = `'${name}' exceeds the 10 MB attachment limit.`;
        continue;
      }
      if (options.keepPreviewFiles) {
        keptPreviewUri = image.uri;
        retainedPickedPreviewUris.add(keptPreviewUri);
        const attachment = composerImageFileAttachment(name, {
          fileUri: keptPreviewUri,
          previewUri: keptPreviewUri,
          sizeBytes: image.sizeBytes,
          mimeType: image.mimeType,
          name: image.name,
        });
        if (typeof attachment === "string") {
          keptPreviewUri = null;
          retainedPickedPreviewUris.delete(image.uri);
          error = attachment;
          continue;
        }
        attachments.push(attachment);
      } else {
        let persistedFileUri: string;
        try {
          persistedFileUri = await persistComposerAttachmentFile(
            image.uri,
            image.name,
            PROVIDER_SEND_TURN_MAX_IMAGE_BYTES,
          );
        } catch {
          error = `Failed to read '${name}'.`;
          continue;
        }
        const attachment = composerImageFileAttachment(name, {
          fileUri: persistedFileUri,
          previewUri: persistedFileUri,
          sizeBytes: image.sizeBytes,
          mimeType: image.mimeType,
          name: image.name,
        });
        if (typeof attachment === "string") {
          await removePersistedComposerAttachmentFile(persistedFileUri);
          error = attachment;
          continue;
        }
        attachments.push(attachment);
      }
    } finally {
      await discardRenderedImages(renderedUris.filter((uri) => uri !== keptPreviewUri));
      if (asset.uri !== keptPreviewUri) await deletePickerCopies([asset.uri]);
    }
  }
  // Picks beyond the attachment limit were never read.
  await deletePickerCopies(result.assets.slice(processed).map((asset) => asset.uri));

  return {
    attachments,
    error,
  };
}

async function pasteComposerClipboardNow(input: { readonly existingCount: number }): Promise<
  | {
      readonly images: ReadonlyArray<DraftComposerImageAttachment>;
      readonly text: null;
      readonly error: string | null;
    }
  | {
      readonly images: readonly [];
      readonly text: string;
      readonly error: null;
    }
> {
  let clipboard: Awaited<ReturnType<typeof loadPasteClipboard>>;
  try {
    clipboard = await loadPasteClipboard();
  } catch (error) {
    return {
      images: [],
      text: null,
      error: error instanceof Error ? error.message : "Clipboard paste is unavailable right now.",
    };
  }

  const remainingSlots = PROVIDER_SEND_TURN_MAX_ATTACHMENTS - input.existingCount;

  if (await clipboard.hasImageAsync()) {
    if (remainingSlots <= 0) {
      return {
        images: [],
        text: null,
        error: `You can attach up to ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS} images per message.`,
      };
    }
    const image = await clipboard.getImageAsync({ format: "png" });
    if (!image) {
      return {
        images: [],
        text: null,
        error: "Clipboard image is unavailable.",
      };
    }

    const pastedBase64 = image.data.split(",")[1] ?? "";
    const fitted = await fitComposerImage({
      uri: image.data,
      mimeType: "image/png",
      base64: pastedBase64,
    });
    try {
      const sizeBytes = fitted ? fitted.sizeBytes : estimateBase64ByteSize(pastedBase64);
      if (sizeBytes <= 0 || sizeBytes > PROVIDER_SEND_TURN_MAX_IMAGE_BYTES) {
        return {
          images: [],
          text: null,
          error: "Clipboard image exceeds the 10 MB attachment limit.",
        };
      }
      const fileUri = fitted
        ? await persistComposerAttachmentFile(
            fitted.uri,
            "pasted-image.png",
            PROVIDER_SEND_TURN_MAX_IMAGE_BYTES,
          )
        : await persistBase64ComposerAttachmentFile(pastedBase64, "pasted-image.png");
      return {
        images: [
          {
            id: uuidv4(),
            type: "image",
            name: "pasted-image.png",
            mimeType: "image/png",
            sizeBytes,
            fileUri,
            previewUri: fileUri,
          },
        ],
        text: null,
        error: null,
      };
    } finally {
      await discardRenderedImages([fitted?.uri]);
    }
  }

  if (await clipboard.hasStringAsync()) {
    const text = await clipboard.getStringAsync();
    return {
      images: [],
      ...(text.length > 0 ? { text, error: null } : { text: null, error: "Clipboard is empty." }),
    };
  }

  return {
    images: [],
    text: null,
    error: "Clipboard does not contain pasteable text or image content.",
  };
}

function mimeTypeFromUri(uri: string): string {
  const ext = uri.split(".").pop()?.toLowerCase();
  switch (ext) {
    case "png":
      return "image/png";
    case "jpg":
    case "jpeg":
      return "image/jpeg";
    case "gif":
      return "image/gif";
    case "webp":
      return "image/webp";
    case "heic":
      return "image/heic";
    default:
      return "image/png";
  }
}

export function isOwnedPastedImageUri(uri: string): boolean {
  try {
    const url = new URL(uri);
    if (url.protocol !== "file:") {
      return false;
    }
    const segments = url.pathname.split("/").filter(Boolean);
    const name = segments.at(-1);
    return (
      segments.at(-2) === OWNED_PASTED_IMAGE_DIRECTORY &&
      (name?.endsWith(".png") === true || name?.endsWith(".gif") === true)
    );
  } catch {
    return false;
  }
}

/**
 * Deletes the app's own copies of pasted images that will not be read, such as a paste into a box
 * that takes none; images elsewhere (the person's photo library) are left alone.
 */
export async function discardPastedImages(uris: ReadonlyArray<string>): Promise<void> {
  const owned = uris.filter(isOwnedPastedImageUri);
  if (owned.length === 0) return;
  const { File } = await loadFileSystem();
  for (const uri of owned) {
    try {
      const file = new File(uri);
      if (file.exists) file.delete();
    } catch (error) {
      console.warn("Failed to remove an unused pasted image", uri, error);
    }
  }
}

async function convertPastedImagesToAttachmentsNow(input: {
  readonly uris: ReadonlyArray<string>;
  readonly existingCount?: number;
}): Promise<{
  readonly attachments: ReadonlyArray<DraftComposerImageAttachment>;
  readonly error: string | null;
}> {
  const { File } = await loadFileSystem();
  const remainingSlots =
    input.existingCount === undefined
      ? Number.POSITIVE_INFINITY
      : PROVIDER_SEND_TURN_MAX_ATTACHMENTS - input.existingCount;
  const attachments: DraftComposerImageAttachment[] = [];
  let error: string | null = null;

  for (const [index, uri] of input.uris.entries()) {
    const temporaryUris = isOwnedPastedImageUri(uri) ? [uri] : [];
    try {
      if (index >= Math.max(0, remainingSlots)) {
        continue;
      }
      const file = new File(uri);
      if (!file.exists) {
        throw new Error("missing file");
      }
      const reportedMimeType = file.type;
      const sourceMimeType = reportedMimeType?.startsWith("image/")
        ? reportedMimeType
        : mimeTypeFromUri(uri);
      let mimeType = isProviderSendTurnSupportedImageMimeType(sourceMimeType)
        ? sourceMimeType
        : "image/jpeg";
      const rendered = mimeType === sourceMimeType ? null : await renderPhoto(uri);
      const fitted = rendered ?? (await fitComposerImage({ uri, mimeType }));
      if (fitted !== null) {
        temporaryUris.push(fitted.uri);
      }
      let candidateUri = fitted?.uri ?? uri;
      let sizeBytes = fitted?.sizeBytes ?? file.size;
      let persistedFileUri: string | null = null;
      if (sizeBytes === null) {
        persistedFileUri = await persistComposerAttachmentFile(
          candidateUri,
          `pasted-image.${mimeType.split("/")[1] ?? "png"}`,
        );
        sizeBytes = new File(persistedFileUri).size ?? 0;
      }
      if (rendered === null && sizeBytes > PROVIDER_SEND_TURN_MAX_IMAGE_BYTES) {
        if (persistedFileUri !== null) {
          await removePersistedComposerAttachmentFile(persistedFileUri);
          persistedFileUri = null;
        }
        const jpeg = await renderPhoto(uri);
        temporaryUris.push(jpeg.uri);
        mimeType = "image/jpeg";
        candidateUri = jpeg.uri;
        sizeBytes = jpeg.sizeBytes;
      }
      if (sizeBytes <= 0 || sizeBytes > PROVIDER_SEND_TURN_MAX_IMAGE_BYTES) {
        if (persistedFileUri !== null) {
          await removePersistedComposerAttachmentFile(persistedFileUri);
        }
        error =
          sizeBytes > 0
            ? "A pasted image exceeds the 10 MB attachment limit."
            : "Could not read a pasted image.";
        continue;
      }
      const name = `pasted-image.${mimeType.split("/")[1] ?? "png"}`;
      const fileUri =
        persistedFileUri ??
        (await persistComposerAttachmentFile(
          candidateUri,
          name,
          PROVIDER_SEND_TURN_MAX_IMAGE_BYTES,
        ));
      attachments.push({
        id: uuidv4(),
        type: "image",
        name,
        mimeType,
        sizeBytes,
        fileUri,
        previewUri: fileUri,
      });
    } catch (cause) {
      console.warn("Failed to read pasted image", uri, cause);
      error = "Could not read a pasted image.";
    } finally {
      for (const temporaryUri of temporaryUris) {
        try {
          const file = new File(temporaryUri);
          if (file.exists) {
            file.delete();
          }
        } catch (error) {
          console.warn("Failed to remove temporary pasted image", temporaryUri, error);
        }
      }
    }
  }

  return { attachments, error };
}

/**
 * The entry points that read picker, camera, paste or render files. Each counts as a user of the
 * composer temp folders for its whole run, so the stale sweep never deletes a file mid-import.
 */
export function pickComposerFiles(
  ...args: Parameters<typeof pickComposerFilesNow>
): ReturnType<typeof pickComposerFilesNow> {
  return usingComposerTempFiles(() => pickComposerFilesNow(...args));
}

export function captureComposerPhoto(
  ...args: Parameters<typeof captureComposerPhotoNow>
): ReturnType<typeof captureComposerPhotoNow> {
  return usingComposerTempFiles(() => captureComposerPhotoNow(...args));
}

export function takePendingComposerCameraPhoto(): ReturnType<typeof takePendingComposerCameraPhotoNow> {
  return usingComposerTempFiles(() => takePendingComposerCameraPhotoNow());
}

export function pasteComposerClipboard(
  ...args: Parameters<typeof pasteComposerClipboardNow>
): ReturnType<typeof pasteComposerClipboardNow> {
  return usingComposerTempFiles(() => pasteComposerClipboardNow(...args));
}

export function convertPastedImagesToAttachments(
  ...args: Parameters<typeof convertPastedImagesToAttachmentsNow>
): ReturnType<typeof convertPastedImagesToAttachmentsNow> {
  return usingComposerTempFiles(() => convertPastedImagesToAttachmentsNow(...args));
}
