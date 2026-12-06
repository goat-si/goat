import type { Node as ProseMirrorNode } from "@tiptap/pm/model";
import type { SkillChipAttrs, TabChipAttrs } from "./composerChipNodes.tsx";

export interface ComposerDraftChips {
  readonly pullRequestChips: ReadonlyArray<TabChipAttrs>;
  readonly skillChips: ReadonlyArray<SkillChipAttrs>;
}

export function extractDraftChips(doc: ProseMirrorNode): ComposerDraftChips {
  const pullRequestChips: TabChipAttrs[] = [];
  const skillChips: SkillChipAttrs[] = [];
  doc.descendants((node) => {
    const a = node.attrs;
    if (node.type.name === "composer-tab" && a.isPullRequest && typeof a.source === "string" && typeof a.tabId === "string" && typeof a.title === "string" && typeof a.url === "string") {
      pullRequestChips.push({ tabId: a.tabId, title: a.title, url: a.url, source: a.source, isPullRequest: true });
    }
    if (node.type.name === "composer-skill" && typeof a.name === "string" && typeof a.label === "string" && typeof a.source === "string") {
      skillChips.push({ name: a.name, label: a.label, source: a.source });
    }
  });
  return { pullRequestChips, skillChips };
}

export function pruneDraftChips(text: string, chips: ComposerDraftChips | undefined): ComposerDraftChips {
  return {
    pullRequestChips: (chips?.pullRequestChips ?? []).filter((chip) => text.includes(chip.source)),
    skillChips: (chips?.skillChips ?? []).filter((chip) => text.includes(chip.source)),
  };
}
