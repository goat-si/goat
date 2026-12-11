// Short model labels for the composer's @-mention and model trigger rows. Same rules and output as GOAT 1's
// resolveModelShortName in packages/client-runtime/src/modelShortName.ts, kept local so the seam does not reach
// into the lifted v1 packages. Only resolveModelShortName is exported; stripModelQualifier, which the seam does not call, is
// left out.

const FAMILY_PREFIXES = ["Claude ", "GPT-", "GPT ", "Gemini ", "Muse ", "Grok "] as const;

// Words that describe a variant within a family rather than name a model. Off the
// family's native provider there is no icon saying which family "4 Pro" belongs to.
const VARIANT_WORDS = new Set([
  "pro",
  "flash",
  "mini",
  "max",
  "lite",
  "nano",
  "ultra",
  "plus",
  "fast",
  "turbo",
  "preview",
  "latest",
  "thinking",
  "reasoning",
  "build",
  "code",
  "image",
  "vision",
  "audio",
  "live",
  "custom",
  "tools",
  "exp",
  "experimental",
  "chat",
  "tts",
  "stt",
  "non",
  "transcribe",
]);

const VERSION = /^v?\d+(?:\.\d+)*[a-z]?$/i;

const VENDOR_PREFIX = /^[A-Z][\w.&\- ]{0,24}: (?=\S)/;

function modelShortName(
  name: string,
  nativeFamilies: ReadonlyArray<string>,
): string | undefined {
  const unprefixed = name.replace(VENDOR_PREFIX, "");
  const short =
    withoutFamily(unprefixed, nativeFamilies) ?? (namesModel(unprefixed) ? unprefixed : name);
  return short === name ? undefined : short;
}

function withoutFamily(name: string, nativeFamilies: ReadonlyArray<string>): string | undefined {
  const prefix = FAMILY_PREFIXES.find((candidate) => name.startsWith(candidate));
  if (!prefix) return undefined;
  const rest = name.slice(prefix.length).trim();
  const keep = nativeFamilies.includes(prefix)
    ? nonVersionWords(rest).length > 0
    : namesModel(rest);
  if (!keep) return undefined;
  return /\s/.test(rest) ? rest : rest.replaceAll("-", " ");
}

function nonVersionWords(text: string): ReadonlyArray<string> {
  return text
    .replace(/\(.*?\)/g, " ")
    .split(/[\s-]+/)
    .filter((word) => word.length > 0 && !VERSION.test(word));
}

function namesModel(text: string): boolean {
  return nonVersionWords(text).some((word) => !VARIANT_WORDS.has(word.toLowerCase()));
}

function nativeModelFamilies(driver: string | null | undefined): ReadonlyArray<string> {
  switch (driver) {
    case "codex":
      return ["GPT-", "GPT "];
    case "claudeAgent":
    case "claudeCloud":
      return ["Claude "];
    case "grok":
      return ["Grok "];
    case "antigravity":
      return ["Gemini "];
    case "muse":
      return ["Muse "];
    default:
      return [];
  }
}

export function resolveModelShortName(
  model: { readonly name: string; readonly shortName?: string | undefined },
  driver: string | null | undefined,
): string | undefined {
  return model.shortName || modelShortName(model.name, nativeModelFamilies(driver));
}
