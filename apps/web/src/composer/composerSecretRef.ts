// What stands for a key in a message. The message carries only a reference: vault:NAME for a saved key, or the host's own
// secret-ref: id for one that it keeps for a single use. Saved drafts read this file before the editor loads, so it must not
// import TipTap (the chip itself is composerSecretAtom.ts).
import type { JSONContent } from "@tiptap/core";
import { isValidPendingKeyName } from "@goat2/client/secret-names";

export interface SecretChipAttrs {
  /** Exactly what the message carries. */
  readonly source: string;
  readonly label: string;
  /** When the host forgets a held key, RFC 3339. Null for a saved one. */
  readonly expiresAt: string | null;
}

const HELD_PREFIX = "secret-ref:";
const HELD_REFERENCE = /secret-ref:[0-9a-f]{32}/g;
const ONLY_HELD_REFERENCE = /^secret-ref:[0-9a-f]{32}$/;

/** Also for chips from a draft or a copied page: what the message carries has to be the reference that the chip shows. */
export function isSecretChipAttrs(value: unknown): value is SecretChipAttrs {
  if (typeof value !== "object" || value === null) return false;
  const chip = value as Partial<SecretChipAttrs>;
  if (typeof chip.source !== "string" || typeof chip.label !== "string" || !isValidPendingKeyName(chip.label)) return false;
  return chip.expiresAt === null ? chip.source === "vault:" + chip.label : typeof chip.expiresAt === "string" && ONLY_HELD_REFERENCE.test(chip.source);
}

export function isSecretChipExpired(chip: SecretChipAttrs, now = Date.now()): boolean {
  return chip.expiresAt !== null && !(Date.parse(chip.expiresAt) > now);
}

/** Removes held references that the host has forgotten, or whose end is not known. */
export function withoutExpiredSecrets(text: string, chips: ReadonlyArray<SecretChipAttrs>, now = Date.now()): string {
  if (!text.includes(HELD_PREFIX)) return text;
  const live = new Set(chips.filter((chip) => !isSecretChipExpired(chip, now)).map((chip) => chip.source));
  return text.replace(HELD_REFERENCE, (source) => (live.has(source) ? source : ""));
}

/** Turns the references of known chips into chips. The same text typed by hand has no chip and stays text. */
export function withSecretChips(content: ReadonlyArray<JSONContent>, chips: ReadonlyArray<SecretChipAttrs> | undefined): JSONContent[] {
  const known = [...(chips ?? [])].sort((a, b) => b.source.length - a.source.length);
  if (known.length === 0) return [...content];
  return content.flatMap((node) => {
    if (node.type !== "text" || !node.text) return [node];
    const out: JSONContent[] = [];
    let rest = node.text;
    while (rest !== "") {
      let at = -1;
      let found: SecretChipAttrs | undefined;
      for (const chip of known) {
        const index = rest.indexOf(chip.source);
        if (index !== -1 && (at === -1 || index < at)) [at, found] = [index, chip];
      }
      if (!found) break;
      if (at > 0) out.push({ ...node, text: rest.slice(0, at) });
      out.push({ type: "composer-secret", attrs: { ...found } });
      rest = rest.slice(at + found.source.length);
    }
    if (rest !== "") out.push({ ...node, text: rest });
    return out;
  });
}
