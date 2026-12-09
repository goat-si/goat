// Bounded re-paging of an oversized GitLab list page (structure gap P3G-PAGING).
//
// v1 reads GitLab lists one `per_page=N&page=P` page per glab call and works out the next cursor from
// the number of items a page returned. The helper caps one glab child at RAW_LIMIT bytes, so a page of
// heavy items (30 merge request diff files, 100 commit diff files, discussions with long notes) used to
// fail the whole read. When such a page overflows, this module reads exactly the same items again as
// aligned smaller pages (N/k items each, pages (P-1)k+1 .. Pk), recursing on a sub-page that still
// overflows, and hands v1 the joined array, so v1's own cursor arithmetic is unchanged. A single item
// above the cap, or a joined page above the budget, is still refused: nothing is ever dropped.
import * as Effect from "effect/Effect";

/** GitLab's `per_page` maximum: larger sizes are not v1 list reads. */
const MAX_PER_PAGE = 100;
/** The joined page's byte budget: v1's largest GitLab list allowance (GitLabPullRequestCli.ts:507). */
export const PAGED_TOTAL_LIMIT = 16 * 1024 * 1024;

export interface PagedPath {
  readonly perPage: number;
  readonly page: number;
  /** The same API path with only the `per_page` and `page` values replaced. */
  at(perPage: number, page: number): string;
}

/** A plain GET list read (`api <path>`, no method, no stdin) with exactly one positive `per_page` of
 * at least 2 and one positive `page`; anything else is not re-paged. */
export function pagedPath(args: readonly string[], stdin: string | undefined): PagedPath | null {
  if (args.length !== 2 || args[0] !== "api" || stdin !== undefined) return null;
  const raw = args[1] ?? "";
  const mark = raw.indexOf("?");
  if (mark < 0 || raw.slice(0, mark) === "graphql") return null;
  const parts = raw.slice(mark + 1).split("&");
  const sizes = parts.filter((part) => part.startsWith("per_page=")), pages = parts.filter((part) => part.startsWith("page="));
  if (sizes.length !== 1 || pages.length !== 1) return null;
  const perPage = positive(sizes[0]?.slice(9) ?? ""), page = positive(pages[0]?.slice(5) ?? "");
  if (perPage === null || page === null || perPage < 2 || perPage > MAX_PER_PAGE) return null;
  const path = raw.slice(0, mark);
  const at = (size: number, number: number) => path + "?" + parts.map((part) =>
    part.startsWith("per_page=") ? "per_page=" + size : part.startsWith("page=") ? "page=" + number : part).join("&");
  return { perPage, page, at };
}

function positive(value: string): number | null {
  return /^[1-9][0-9]{0,8}$/u.test(value) ? Number(value) : null;
}

/** The smallest prime factor, so each split keeps sub-pages aligned to the original page. */
function smallestFactor(value: number): number {
  for (let factor = 2; factor * factor <= value; factor++) if (value % factor === 0) return factor;
  return value;
}

/** One glab read of a path: its stdout, or `null` when stdout went over the per-call cap. */
export type PageRead<E> = (path: string) => Effect.Effect<string | null, E>;
export type SplitOutcome = { readonly kind: "ok"; readonly stdout: string } | { readonly kind: "too_large" } | { readonly kind: "invalid" };
type Range = "full" | "short" | "too_large" | "invalid";

/** Re-read the overflowing page `paged` as aligned sub-pages, in order, within `budget` bytes. */
export function readSplitPage<E>(paged: PagedPath, read: PageRead<E>, budget = PAGED_TOTAL_LIMIT): Effect.Effect<SplitOutcome, E> {
  return Effect.suspend(() => {
    const items: unknown[] = [];
    let bytes = 0;
    // Splits [(page-1)*size, page*size) into aligned sub-pages and reads them in order.
    const split = (size: number, page: number): Effect.Effect<Range, E> => Effect.gen(function* () {
      if (size === 1) return "too_large";
      const factor = smallestFactor(size), sub = size / factor;
      for (let index = 0; index < factor; index++) {
        const outcome = yield* range(sub, (page - 1) * factor + 1 + index);
        if (outcome !== "full") return outcome;
      }
      return "full";
    });
    const range = (size: number, page: number): Effect.Effect<Range, E> => Effect.gen(function* () {
      const stdout = yield* read(paged.at(size, page));
      if (stdout === null) return yield* split(size, page);
      bytes += Buffer.byteLength(stdout, "utf8");
      if (bytes > budget) return "too_large";
      let parsed: unknown;
      // GitLab answers a page past the end with an explicit []: empty output is never a short page.
      try { parsed = JSON.parse(stdout); } catch { return "invalid"; }
      if (!Array.isArray(parsed) || parsed.length > size) return "invalid";
      items.push(...parsed);
      // A short sub-page is the end of the list: later sub-pages would be empty.
      return parsed.length < size ? "short" : "full";
    });
    return split(paged.perPage, paged.page).pipe(Effect.map((outcome): SplitOutcome =>
      outcome === "too_large" || outcome === "invalid" ? { kind: outcome } : { kind: "ok", stdout: JSON.stringify(items) }));
  });
}
