// Which skills a sent message names: the composer's own `$` catalog for this thread (owner bug 2026-12-04). GOAT 1
// passed its provider skills to the timeline (ChatView.tsx -> MessagesTimeline `skills`) and drew each installed
// `$name` with SkillInlineText; the phone decides the same way (enrichedSkillLinkRegex over the thread's skills).
// An unknown `$word` is not in this list and stays plain text.
import type { ServerProviderSkill } from "@goat2/contracts";
import type { SkillSourceKind } from "../../../../composer/composerCatalogTypes.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useRemoteThreadMachine } from "../remote/RemoteSurfaceNotice.tsx";
import { buildSkillTriggerItems } from "../composer/composerSkillSlashSources.ts";
import { useComposerSkillSources } from "../composer/useComposerSkillSources.ts";

// Every installed skill counts, the other harnesses' too: the message was already sent with it.
const ALL_HARNESSES: ReadonlySet<SkillSourceKind> = new Set<SkillSourceKind>([
  "workspace",
  "goat",
  "antigravity",
  "codex",
  "claude",
  "agents",
  "builtIn",
]);
const NO_SKILLS: ReadonlyArray<ServerProviderSkill> = [];

/** Whether any of these texts may name a `$skill`, so the catalog is worth loading. A cheap first look only: whether
 * a word really is an installed skill is matchInlineSkills' decision when the bubble draws (SkillInlineText). */
// Markdown may wrap the token (`**$cxc-loop**`); a skill name has a letter, so `$5` loads nothing.
const MAY_NAME_SKILL = /(?:^|[\s*_~([])\p{Sc}[A-Za-z0-9:_-]*[A-Za-z]/u;
const namesSkillsByItems = new WeakMap<object, boolean>();
export function itemsMayNameSkills(items: ReadonlyArray<{ readonly item: object }>): boolean {
  const known = namesSkillsByItems.get(items);
  if (known !== undefined) return known;
  const result = items.some(({ item }) => "text" in item && typeof item.text === "string" && MAY_NAME_SKILL.test(item.text));
  namesSkillsByItems.set(items, result);
  return result;
}

export function useThreadMessageSkills(input: {
  readonly threadId: string | null;
  readonly cwd: string | null;
  /** False until a message names a skill: no catalog read for threads that never use one. */
  readonly enabled: boolean;
}): ReadonlyArray<ServerProviderSkill> {
  const client = useOptionalHostClient();
  const threadMachine = useRemoteThreadMachine(input.threadId);
  const sources = useComposerSkillSources({
    client,
    threadId: input.threadId,
    cwd: input.cwd,
    threadMachine,
    machine: threadMachine,
    load: input.enabled,
  });
  const { catalogSkills, globalSkills, disabledGlobalSkills, disabledBuiltInSkills } = sources;
  if (!input.enabled) return NO_SKILLS;
  const items = buildSkillTriggerItems({
    query: "",
    catalogSkills,
    globalSkills,
    disabledGlobalSkills,
    disabledBuiltInSkills,
    expandedOtherHarnesses: ALL_HARNESSES,
  });
  const skills: ServerProviderSkill[] = [];
  const seen = new Set<string>();
  for (const item of items) {
    if (item.kind !== "skill" || seen.has(item.name)) continue;
    seen.add(item.name);
    const entry =
      catalogSkills?.find((skill) => skill.name === item.name) ??
      globalSkills.find((skill) => skill.name === item.name);
    const description = entry?.description?.trim() || item.description.trim();
    skills.push({
      name: item.name,
      // No path (a built-in the host did not list): the chip offers no "View instructions".
      path: entry?.path?.trim() ?? "",
      enabled: true,
      ...(item.displayName.trim() && item.displayName !== item.name ? { displayName: item.displayName.trim() } : {}),
      ...(description ? { description } : {}),
    });
  }
  return skills.length > 0 ? skills : NO_SKILLS;
}
