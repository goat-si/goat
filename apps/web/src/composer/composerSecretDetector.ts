// The first look for keys in composer text, and the way to the real detector. The detector and its rules are a chunk of
// their own, so that no first frame carries them.
import { mayContainPastedSecret } from "@goat2/client/secret-paste";
import type { ComposerSecretMatch } from "./composerSecretIsolation.ts";

export type SecretFinder = (text: string) => ReadonlyArray<ComposerSecretMatch>;

// Literal prefixes for every rule in COMPOSER_SECRET_RULE_IDS (zero regexes, O(n) scan). mayContainPastedSecret adds
// the paste scanner's own prefixes and `.env` lines.
const SECRET_LITERAL_PREFIXES: ReadonlyArray<string> = [
  "-----BEGIN ",
  "sk-",
  "ghp_",
  "gho_",
  "ghu_",
  "ghs_",
  "ghr_",
  "github_pat_",
  "glpat-",
  "gldt-",
  "glrt-",
  "glcbt-",
  "gloas-",
  "glptt-",
  "xai-",
  "AIza",
  "ya29.",
  "xox",
  "xapp-",
  "goat_mcp_",
  "g2s1.",
  "AKIA",
  "ASIA",
  "sk_live_",
  "rk_live_",
  "hf_",
  "npm_",
  "pypi-",
  "gsk_",
  "pplx-",
  "lin_api_",
  "eyJ",
];

// Characters without a width that split a key. Between other letters they have a meaning.
export const SPLIT_KEY = /(?<=[\w.+/= -])(?:\u00AD|\u034F|\u061C|\u180E|[\u200B-\u200F\u202A-\u202E\u2060-\u2069]|[\uFE00-\uFE0F]|\uFEFF)+(?=[\w.+/=-])/g;

/** Fast, and true for much ordinary text too. Only the finder knows. */
export function mightContainSecret(raw: string): boolean {
  const text = raw.replace(SPLIT_KEY, "");
  for (const prefix of SECRET_LITERAL_PREFIXES) {
    if (text.includes(prefix)) return true;
  }
  if (mayContainPastedSecret(text)) return true;
  const lower = text.toLowerCase();
  return lower.includes("bearer ") || lower.includes("bearer\t");
}

let cachedFinder: SecretFinder | null = null;
/** Null until something loaded it. */
export const loadedSecretFinder = () => cachedFinder;

let finderPromise: Promise<SecretFinder> | null = null;

export function loadSecretFinder(): Promise<SecretFinder> {
  if (cachedFinder) return Promise.resolve(cachedFinder);
  if (!finderPromise) {
    finderPromise = import("./composerSecretIsolation.ts").then(
      (mod) => {
        cachedFinder = mod.findComposerSecrets;
        return mod.findComposerSecrets;
      },
      (error: unknown) => {
        finderPromise = null;
        throw error;
      },
    );
  }
  return finderPromise;
}
