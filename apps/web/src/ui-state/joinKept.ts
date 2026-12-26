// One place can hold two texts: what the person typed before a host restart, and what they typed while their account was
// not confirmed yet. Neither is lost: the earlier text comes first. Only written text is joined. A time, a choice or the
// version an edit began from is one value, and the earlier one stays.
import { issueRepositoryKey } from "../forge/issueCreateGuard.ts";
import { joinTyped } from "../host/ownerHandover.ts";

/**
 * What a place holds: one text, one choice (the later one counts), a list of names (all count), or a form whose written fields are named by path
 * ("*" is any key). `later`: the later one of its choices counts too, as in the request dock (dock/keptDocks.ts).
 * `target`: the field that says where the text goes, and what makes two of them the same. Two texts for different targets
 * leave it null, and the person chooses.
 */
type KeptRule = "text" | "choice" | "names" | { readonly written: readonly string[]; readonly later?: true; readonly target?: { readonly field: string; readonly key: (target: never) => string } };
const EDIT: KeptRule = { written: ["text"] };

/** Every form that keeps text (the first part of keptPlace). */
const RULES = {
  "artifact": EDIT,
  "bot-settings": { written: ["*.identity.name.value", "*.identity.purpose.value", "*.instructions.value"] },
  "bot-tools": { written: ["*.text"] },
  "cloud-handoff": "text",
  "cloud-message": "text",
  "commit-style-instructions": EDIT,
  "connector-instructions": EDIT,
  "deployment-review": "text",
  "diff-comment": EDIT,
  "git-dialog": { written: ["message", "title", "body"] },
  "global-instructions": EDIT,
  "inbox-answer": { written: ["text", "*.customAnswer"], later: true },
  "issue-comment": "text",
  "issue-edit": { written: ["title", "body"] },
  "memory-edited-file": "choice",
  "memory-file": EDIT,
  "memory-not-saved": "names",
  "memory-save": "choice",
  "memory-save-end": "choice",
  "message-edit": "text",
  "new-bot": { written: ["name", "purpose"] },
  "new-issue": { written: ["title", "body"], target: { field: "repository", key: issueRepositoryKey } },
  "new-routine": { written: ["title", "prompt", "gateScript"] },
  "new-secret": { written: ["name", "description"] },
  "new-team-routine": { written: ["name", "steps.*.prompt"] },
  "open-routine-form": "choice",
  "pr-description": EDIT,
  "pr-discussion": { written: ["*"] },
  "proactive-draft": EDIT,
  "problem-report": "text",
  "project-scripts": { written: ["*.draft.name", "*.draft.command"] },
  "thread-title-instructions": EDIT,
} satisfies Record<string, KeptRule>;
export type KeptFormName = keyof typeof RULES;

const ONE_LINE = new Set(["name", "title"]);

function joinText(earlier: string, typed: string, oneLine: boolean): string {
  // One of them goes on from the other: a form filled in from a template, or the same sentence written further. Standing
  // somewhere inside the other text says nothing: "ship it" is not part of "Do not ship it before Monday".
  if (earlier.trim().startsWith(typed.trim())) return earlier;
  if (typed.trim().startsWith(earlier.trim())) return typed;
  return oneLine ? earlier + " " + typed : joinTyped(earlier, typed);
}

const isGroup = (value: unknown): value is Readonly<Record<string, unknown>> => typeof value === "object" && value !== null;

/** `written`: the paths of the written fields from here on. */
function joinFields(earlier: unknown, typed: unknown, written: readonly (readonly string[])[], later: boolean, field: string): unknown {
  if (earlier === undefined) return typed;
  if (typed === undefined) return earlier;
  if (typeof earlier === "string" && typeof typed === "string" && written.some((path) => path.length === 0)) return joinText(earlier, typed, ONE_LINE.has(field));
  if (written.some((path) => path.length > 0) && isGroup(earlier) && isGroup(typed) && Array.isArray(earlier) === Array.isArray(typed)) {
    const joined: Record<string, unknown> = { ...earlier };
    for (const [key, value] of Object.entries(typed)) {
      const below = written.filter(([head]) => head === "*" || head === key).map((path) => path.slice(1));
      joined[key] = joinFields(Object.hasOwn(earlier, key) ? earlier[key] : undefined, value, below, later, key === "value" ? field : key);
    }
    return Array.isArray(earlier) ? Object.values(joined) : joined;
  }
  return later ? typed ?? earlier : earlier;
}

const ruleOf = (place: string): KeptRule => RULES[(JSON.parse(place) as [KeptFormName])[0]];

function sameTarget(rule: KeptRule, earlier: unknown, typed: unknown): boolean {
  if (typeof rule === "string" || rule.target === undefined || !isGroup(earlier) || !isGroup(typed)) return true;
  const { field, key } = rule.target;
  const keyOf = (form: Readonly<Record<string, unknown>>) => (form[field] ? key(form[field] as never) : null);
  return keyOf(earlier) === keyOf(typed);
}

/** `place` comes from keptPlace. */
export function joinKept(place: string, earlier: unknown, typed: unknown): unknown {
  const rule = ruleOf(place);
  if (rule === "choice") return typed;
  if (rule === "names") return [...new Set([...earlier as string[], ...typed as string[]])];
  if (rule === "text") return joinFields(earlier, typed, [[]], false, "");
  if (rule.target !== undefined && isGroup(earlier) && isGroup(typed)) {
    const empty = (form: Readonly<Record<string, unknown>>) => rule.written.every((field) => String(form[field] ?? "").trim() === "");
    if (empty(typed)) return earlier;
    if (empty(earlier)) return typed;
    if (!sameTarget(rule, earlier, typed)) earlier = { ...earlier, [rule.target.field]: null };
  }
  return joinFields(earlier, typed, rule.written.map((path) => path.split(".")), rule.later === true, "");
}

/** The written text in `value`, each with where it stands. */
function textsIn(value: unknown, written: readonly (readonly string[])[], at = ""): string[] {
  if (typeof value === "string") return value.trim() !== "" && written.some((path) => path.length === 0) ? [at + "=" + value.trim()] : [];
  if (!isGroup(value)) return [];
  return Object.entries(value).flatMap(([key, item]) =>
    textsIn(item, written.filter(([head]) => head === "*" || head === key).map((path) => path.slice(1)), at + "/" + key));
}

/**
 * What stays of the `earlier` text once `sent`, which it was joined to, went out: nothing when all of it was in there, so
 * that it is not sent a second time.
 */
export function leftOfKept(place: string, earlier: unknown, sent: unknown): unknown {
  const rule = ruleOf(place);
  if (rule === "names") {
    const left = (earlier as string[]).filter((name) => !(sent as string[]).includes(name));
    return left.length > 0 ? left : undefined;
  }
  if (rule === "choice") return JSON.stringify(earlier) === JSON.stringify(sent) ? undefined : earlier;
  const written = rule === "text" ? [[]] : rule.written.map((path) => path.split("."));
  if (textsIn(earlier, written).length === 0 || !sameTarget(rule, earlier, sent)) return earlier;
  const all = (value: unknown) => JSON.stringify(textsIn(value, written).sort());
  return all(joinKept(place, earlier, sent)) === all(sent) ? undefined : earlier;
}
