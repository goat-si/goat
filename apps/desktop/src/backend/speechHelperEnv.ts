// The speech helper (apps/speech-helper: local speech-to-text over stdio JSONL, transcribe-cpp as in GOAT 1) ships in the
// packaged app as Contents/Resources/speech-helper/{package.json,dist,node_modules}. The host starts it per dictation
// with the app's own Electron binary as Node, like the forge helper (forgeHelperEnv.ts) and GOAT 1, which spawns its
// speech worker from process.execPath with ELECTRON_RUN_AS_NODE (apps/server/src/speech/native.ts:207-216 @ 916b5ccc1b2).
// The host sets ELECTRON_RUN_AS_NODE on the helper child only (GOAT2_SPEECH_HELPER_RUN_AS_NODE).
import { join } from "node:path";

export const SPEECH_HELPER_ENV_NAMES = [
  "GOAT2_SPEECH_HELPER_ENTRY",
  "GOAT2_SPEECH_HELPER_NODE",
  "GOAT2_SPEECH_HELPER_RUN_AS_NODE",
] as const;

export interface SpeechHelperLocation {
  readonly packaged: boolean;
  readonly resourcesPath: string;
  /** The app's Electron binary (process.execPath). */
  readonly execPath: string;
  readonly exists: (path: string) => boolean;
}

/**
 * Points the host at the bundled speech helper. A packaged app always uses its own bundle: inherited values are
 * dropped, and a bundle without the helper leaves the three names unset (the host then reports that this build has no
 * speech engine). An unpackaged run keeps whatever the developer set. Returns the helper entry, or null.
 */
export function applySpeechHelperEnv(env: NodeJS.ProcessEnv, location: SpeechHelperLocation): string | null {
  if (!location.packaged) return env.GOAT2_SPEECH_HELPER_ENTRY ?? null;
  for (const name of SPEECH_HELPER_ENV_NAMES) delete env[name];
  const entry = join(location.resourcesPath, "speech-helper", "dist", "main.js");
  if (!location.exists(entry)) return null;
  env.GOAT2_SPEECH_HELPER_ENTRY = entry;
  env.GOAT2_SPEECH_HELPER_NODE = location.execPath;
  env.GOAT2_SPEECH_HELPER_RUN_AS_NODE = "1";
  return entry;
}
