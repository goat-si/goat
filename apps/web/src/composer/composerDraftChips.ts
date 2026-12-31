import type { Node as ProseMirrorNode } from "@tiptap/pm/model";
import type { SkillChipAttrs, TabChipAttrs } from "./composerChipNodes.tsx";
import { isSecretChipAttrs, type SecretChipAttrs } from "./composerSecretRef.ts";

export interface ComposerDraftChips {
  readonly pullRequestChips: ReadonlyArray<TabChipAttrs>;
  readonly skillChips: ReadonlyArray<SkillChipAttrs>;
  readonly secretChips?: ReadonlyArray<SecretChipAttrs> | undefined;
}

const list = (value: unknown): ReadonlyArray<Record<string, unknown>> =>
  Array.isArray(value) ? value.filter((item) => typeof item === "object" && item !== null) : [];
const hasText = (item: Record<string, unknown>, ...keys: ReadonlyArray<string>) => keys.every((key) => typeof item[key] === "string");

function asDraftChips(tabs: ReadonlyArray<Record<string, unknown>>, skills: ReadonlyArray<Record<string, unknown>>, secrets: ReadonlyArray<unknown>): ComposerDraftChips {
  const secretChips = secrets.filter(isSecretChipAttrs).map(({ source, label, expiresAt }) => ({ source, label, expiresAt }));
  return {
    pullRequestChips: tabs
      .filter((a) => a.isPullRequest === true && hasText(a, "tabId", "title", "url", "source"))
      .map((a) => ({ tabId: String(a.tabId), title: String(a.title), url: String(a.url), source: String(a.source), isPullRequest: true })),
    skillChips: skills
      .filter((a) => hasText(a, "name", "label", "source"))
      .map((a) => ({ name: String(a.name), label: String(a.label), source: String(a.source) })),
    ...(secretChips.length > 0 ? { secretChips } : {}),
  };
}

export function extractDraftChips(doc: ProseMirrorNode): ComposerDraftChips {
  const found: Record<string, Array<Record<string, unknown>>> = {};
  doc.descendants((node) => {
    (found[node.type.name] ??= []).push(node.attrs);
  });
  return asDraftChips(found["composer-tab"] ?? [], found["composer-skill"] ?? [], found["composer-secret"] ?? []);
}

/** Chips as they were saved. Anything that is not a chip is left out. */
export function readDraftChips(raw: unknown): ComposerDraftChips | undefined {
  if (typeof raw !== "object" || raw === null) return undefined;
  const saved = raw as Record<string, unknown>;
  return asDraftChips(list(saved.pullRequestChips), list(saved.skillChips), list(saved.secretChips));
}

export function pruneDraftChips(text: string, chips: ComposerDraftChips | undefined): ComposerDraftChips {
  const secretChips = chips?.secretChips?.filter((chip) => text.includes(chip.source)) ?? [];
  return {
    pullRequestChips: (chips?.pullRequestChips ?? []).filter((chip) => text.includes(chip.source)),
    skillChips: (chips?.skillChips ?? []).filter((chip) => text.includes(chip.source)),
    ...(secretChips.length > 0 ? { secretChips } : {}),
  };
}

export function joinDraftChips(earlier: ComposerDraftChips | undefined, later: ComposerDraftChips | undefined): ComposerDraftChips {
  const secretChips = [...(earlier?.secretChips ?? []), ...(later?.secretChips ?? [])];
  return {
    pullRequestChips: [...(earlier?.pullRequestChips ?? []), ...(later?.pullRequestChips ?? [])],
    skillChips: [...(earlier?.skillChips ?? []), ...(later?.skillChips ?? [])],
    ...(secretChips.length > 0 ? { secretChips } : {}),
  };
}

export function areDraftChipsEqual(a: ComposerDraftChips | undefined, b: ComposerDraftChips | undefined): boolean {
  const key = (chips: ComposerDraftChips | undefined) =>
    JSON.stringify([
      (chips?.pullRequestChips ?? []).map((chip) => [chip.tabId, chip.source, chip.title, chip.url]),
      (chips?.skillChips ?? []).map((chip) => [chip.name, chip.label, chip.source]),
      (chips?.secretChips ?? []).map((chip) => [chip.source, chip.label, chip.expiresAt]),
    ]);
  return key(a) === key(b);
}
