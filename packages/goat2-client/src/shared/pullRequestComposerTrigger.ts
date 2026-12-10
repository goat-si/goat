import { replaceTextRange } from "./composerTrigger.ts";

// The v1 contract types (PullRequestActor, PullRequestReferenceCandidate, PullRequestCapabilities,
// PullRequestFilterOptions) as far as these helpers read them; the v1 shim
// (packages/v1/shared/src/pullRequestComposerTrigger.ts) checks the contract types still fit them.
export type PullRequestReferenceSigil = "#" | "!";

export interface PullRequestActorFields {
  readonly login: string;
  readonly name: string | null;
}

export interface PullRequestReferenceFields {
  readonly reference: string;
  readonly number: number;
  readonly title: string;
}

export type PullRequestComposerTrigger = {
  readonly query: string;
  readonly rangeStart: number;
  readonly rangeEnd: number;
} & (
  | { readonly kind: "mention"; readonly sigil: "@" }
  | { readonly kind: "reference"; readonly sigil: PullRequestReferenceSigil }
);

// Display-name queries can use any script; combining marks cannot start a name.
const TOKEN = /^(?:@([\p{L}\p{N}_][\p{L}\p{M}\p{N}_.-]*)?|([#!])([\p{L}\p{N}_-]*))$/u;

/** What a pull request's host can complete; absent fields complete nothing. */
export interface PullRequestCompletionSupport {
  readonly mentions?: boolean | undefined;
  readonly referenceSigils?: ReadonlyArray<string> | undefined;
}

/**
 * The `@login`, `#123` or `!123` being typed at the caret, when the caret sits at its end and the
 * host completes that sigil.
 */
export function detectPullRequestComposerTrigger(
  text: string,
  cursor: number,
  support: PullRequestCompletionSupport,
): PullRequestComposerTrigger | null {
  const end = Math.max(0, Math.min(text.length, cursor));
  const next = text[end];
  if (next !== undefined && !/\s/.test(next)) return null;
  let start = end;
  while (start > 0 && !/\s/.test(text[start - 1] ?? "")) start -= 1;
  const match = TOKEN.exec(text.slice(start, end));
  if (!match) return null;
  const sigil = match[2];
  if (sigil === "#" || sigil === "!") {
    return support.referenceSigils?.includes(sigil)
      ? { kind: "reference", sigil, query: match[3] ?? "", rangeStart: start, rangeEnd: end }
      : null;
  }
  return support.mentions === true
    ? { kind: "mention", sigil: "@", query: match[1] ?? "", rangeStart: start, rangeEnd: end }
    : null;
}

/** Replaces the trigger with `token` and leaves the caret past the space after it. */
export function insertPullRequestCompletion(
  text: string,
  trigger: PullRequestComposerTrigger,
  token: string,
): { text: string; cursor: number } {
  const followedBySpace = /[ \t]/.test(text[trigger.rangeEnd] ?? "");
  if (!followedBySpace) {
    return replaceTextRange(text, trigger.rangeStart, trigger.rangeEnd, `${token} `);
  }
  const inserted = replaceTextRange(text, trigger.rangeStart, trigger.rangeEnd, token);
  return { ...inserted, cursor: inserted.cursor + 1 };
}

/** The key a debounce delays: the trigger's sigil and its host search, or `null` with no trigger. */
export function pullRequestCompletionKey(
  trigger: Pick<PullRequestComposerTrigger, "sigil" | "query"> | null,
): string | null {
  return trigger === null ? null : `${trigger.sigil}${trigger.query.slice(0, 100)}`;
}

/**
 * The search to send for `trigger` given a debounced key. Until a key for this sigil settles, the
 * host is asked for its unsearched list, which narrows locally, so a burst of typing sends one query.
 */
export function debouncedPullRequestCompletionSearch(
  trigger: Pick<PullRequestComposerTrigger, "sigil">,
  debouncedKey: string | null,
): string | undefined {
  return debouncedKey?.startsWith(trigger.sigil)
    ? debouncedKey.slice(trigger.sigil.length) || undefined
    : undefined;
}

export function narrowPullRequestMentions<A extends { login: string; name: string | null }>(
  users: ReadonlyArray<A>,
  typed: string,
  limit: number,
): A[] {
  const needle = typed.toLowerCase();
  return users
    .filter(
      (user) =>
        user.login.toLowerCase().includes(needle) ||
        (user.name?.toLowerCase().includes(needle) ?? false),
    )
    .slice(0, limit);
}

/** Candidates the typed sigil links, by number prefix or title. */
export function narrowPullRequestReferences<
  A extends { reference: string; number: number; title: string },
>(
  candidates: ReadonlyArray<A>,
  trigger: Pick<PullRequestComposerTrigger, "sigil" | "query">,
  limit: number,
): A[] {
  const needle = trigger.query.toLowerCase();
  return candidates
    .filter(
      (candidate) =>
        candidate.reference.startsWith(trigger.sigil) &&
        (String(candidate.number).startsWith(needle) ||
          candidate.title.toLowerCase().includes(needle)),
    )
    .slice(0, limit);
}

export type PullRequestCompletion<
  Actor extends PullRequestActorFields = PullRequestActorFields,
  Candidate extends PullRequestReferenceFields = PullRequestReferenceFields,
> =
  | { readonly kind: "mention"; readonly token: string; readonly actor: Actor }
  | {
      readonly kind: "reference";
      readonly token: string;
      readonly candidate: Candidate;
    };

/** The host's options for `trigger`, narrowed to what is typed now. */
export function pullRequestCompletions<
  Actor extends PullRequestActorFields,
  Candidate extends PullRequestReferenceFields,
>(
  trigger: PullRequestComposerTrigger | null,
  options: {
    readonly authors: ReadonlyArray<Actor>;
    readonly references: ReadonlyArray<Candidate>;
  } | null,
  limit: number,
): ReadonlyArray<PullRequestCompletion<Actor, Candidate>> {
  if (trigger === null) return [];
  return trigger.kind === "mention"
    ? narrowPullRequestMentions(options?.authors ?? [], trigger.query, limit).map((actor) => ({
        kind: "mention",
        token: `@${actor.login}`,
        actor,
      }))
    : narrowPullRequestReferences(options?.references ?? [], trigger, limit).map((candidate) => ({
        kind: "reference",
        token: candidate.reference,
        candidate,
      }));
}
