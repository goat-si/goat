// One place can hold two texts: what the person typed before a host restart, and what they typed while their account was
// not confirmed yet. Neither is lost: the earlier text comes first. Only written text is joined. A time, a choice or the
// version an edit began from is one value, and the earlier one stays.
import { joinTyped } from "../host/ownerHandover.ts";

/**
 * What a place holds: one text, one choice (the later one counts), or a form whose written fields are named by path
 * ("*" is any key). `later`: the later one of its choices counts too, as in the request dock (dock/keptDocks.ts).
 * `target`: the field that says where the text goes. Two texts for different targets leave it null, and the person chooses.
 */
type KeptRule = "text" | "choice" | { readonly written: readonly string[]; readonly later?: true; readonly target?: string };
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
  "message-edit": "text",
  "new-bot": { written: ["name", "purpose"] },
  "new-issue": { written: ["title", "body"], target: "repository" },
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
  // One of them holds the other: a form filled in from a template, or the same sentence written further.
  if (earlier.includes(typed.trim())) return earlier;
  if (typed.includes(earlier.trim())) return typed;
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

/** `place` comes from keptPlace. */
export function joinKept(place: string, earlier: unknown, typed: unknown): unknown {
  const [form] = JSON.parse(place) as [KeptFormName];
  const rule: KeptRule = RULES[form];
  if (rule === "choice") return typed;
  if (rule === "text") return joinFields(earlier, typed, [[]], false, "");
  if (rule.target !== undefined && isGroup(earlier) && isGroup(typed)) {
    const empty = (form: Readonly<Record<string, unknown>>) => rule.written.every((field) => String(form[field] ?? "").trim() === "");
    if (empty(typed)) return earlier;
    if (empty(earlier)) return typed;
    if (JSON.stringify(earlier[rule.target]) !== JSON.stringify(typed[rule.target])) {
      earlier = { ...earlier, [rule.target]: null };
    }
  }
  return joinFields(earlier, typed, rule.written.map((path) => path.split(".")), rule.later === true, "");
}
