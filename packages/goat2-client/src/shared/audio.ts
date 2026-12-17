import { GENERIC_MIME_TYPES } from "./image.ts";

const CANONICAL_AUDIO_MIME_TYPES = new Map<string, string>([
  ["audio/wav", "audio/wav"],
  ["audio/x-wav", "audio/wav"],
  ["audio/wave", "audio/wav"],
  ["audio/mpeg", "audio/mpeg"],
  ["audio/mp3", "audio/mpeg"],
  ["audio/mp4", "audio/mp4"],
  ["audio/m4a", "audio/mp4"],
  ["audio/x-m4a", "audio/mp4"],
  ["audio/webm", "audio/webm"],
  ["audio/ogg", "audio/ogg"],
  ["audio/opus", "audio/ogg"],
  ["audio/flac", "audio/flac"],
  ["audio/x-flac", "audio/flac"],
  ["audio/aac", "audio/aac"],
  ["audio/x-aac", "audio/aac"],
  ["audio/aiff", "audio/aiff"],
  ["audio/x-aiff", "audio/aiff"],
]);

const AUDIO_MIME_TYPE_BY_EXTENSION = new Map<string, string>([
  ["wav", "audio/wav"],
  ["mp3", "audio/mpeg"],
  ["m4a", "audio/mp4"],
  ["weba", "audio/webm"],
  ["ogg", "audio/ogg"],
  ["oga", "audio/ogg"],
  ["opus", "audio/ogg"],
  ["flac", "audio/flac"],
  ["aac", "audio/aac"],
  ["aiff", "audio/aiff"],
  ["aif", "audio/aiff"],
]);

/**
 * Resolve a canonical audio MIME type using an explicit allowlist.
 *
 * Avoids broad `audio/*` prefix matching so non-audio files reported as legacy tracker MIMEs
 * (such as `go.mod` -> `audio/x-mod` on macOS) are never misclassified as audio.
 * Deliberately excludes `.webm` from generic-MIME extension fallback so video `.webm` stays video.
 */
export function audioMimeType(attachment: {
  readonly name: string;
  readonly mimeType: string;
}): string | null {
  const mimeType = attachment.mimeType.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  const canonical = CANONICAL_AUDIO_MIME_TYPES.get(mimeType);
  if (canonical !== undefined) return canonical;
  if (mimeType !== "" && !GENERIC_MIME_TYPES.has(mimeType)) return null;
  const dotIndex = attachment.name.lastIndexOf(".");
  return dotIndex < 0
    ? null
    : (AUDIO_MIME_TYPE_BY_EXTENSION.get(attachment.name.slice(dotIndex + 1).toLowerCase()) ?? null);
}
