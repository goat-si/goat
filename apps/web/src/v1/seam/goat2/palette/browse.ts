// Verbatim functions from packages/client-runtime/src/state/filesystem.ts:79-169 @ 916b5ccc1b2; entry type adapted to the GOAT 2 contract.
import type { DirectoryBrowseEntry } from "@goat2/contracts-rs";
import { scoreQueryMatch } from "@goat/shared/searchRanking";

export function browseRequestPath(directoryPath: string, filterQuery: string, truncated: boolean): string {
  return truncated && filterQuery ? `${directoryPath}${filterQuery}` : directoryPath;
}

export function browseErrorMessage(error: { code?: string; reason?: string; message: string }): string | null {
  return error.code === 'not_found' && error.reason === 'path_missing' ? null : error.message;
}

export function filterFilesystemBrowseEntries(
  entries: ReadonlyArray<DirectoryBrowseEntry>,
  query: string,
) {
  // macOS Finder stores names decomposed (NFD), while typed text is composed (NFC).
  const normalizedQuery = query.normalize("NFC");
  const lowerQuery = query.toLowerCase();
  const lowerNormalizedQuery = normalizedQuery.toLowerCase();
  const showHidden = query.startsWith(".");
  const candidates = entries.filter((entry) => showHidden || !entry.name.startsWith("."));
  const ranking = {
    exactBase: 0,
    prefixBase: 1000,
    boundaryBase: 2000,
    includesBase: 3000,
    fuzzyBase: 4000,
    boundaryMarkers: [" ", "-", "_", "."],
  };
  const visibleEntries =
    lowerQuery === ""
      ? candidates
      : candidates
          .flatMap((entry) => {
            const raw = entry.name.toLowerCase();
            const normalized = entry.name.normalize("NFC").toLowerCase();
            const rawScore = scoreQueryMatch({ ...ranking, value: raw, query: lowerQuery });
            const normalizedScore =
              raw === normalized && lowerQuery === lowerNormalizedQuery
                ? rawScore
                : scoreQueryMatch({
                    ...ranking,
                    value: normalized,
                    query: lowerNormalizedQuery,
                  });
            const score = Math.min(rawScore ?? Infinity, normalizedScore ?? Infinity);
            return score === Infinity ? [] : [{ entry, score }];
          })
          .sort((left, right) => left.score - right.score)
          .map(({ entry }) => entry);
  const normalizedMatches = visibleEntries.filter(
    (entry) => entry.name.normalize("NFC") === normalizedQuery,
  );
  const exactEntry =
    query.length > 0
      ? (visibleEntries.find((entry) => entry.name === query) ??
        (normalizedMatches.length === 1 ? normalizedMatches[0] : null))
      : null;

  return { visibleEntries, exactEntry };
}

/** Shell-style Tab: a single match enters the directory, several extend to their common prefix. */
export function getFilesystemBrowseTabCompletion(
  visibleEntries: ReadonlyArray<DirectoryBrowseEntry>,
  filterQuery: string,
): { readonly name: string; readonly isComplete: boolean } | null {
  const lowerQuery = filterQuery.toLowerCase();
  const lowerNormalizedQuery = filterQuery.normalize("NFC").toLowerCase();
  const prefixEntries = visibleEntries.filter(
    (entry) =>
      entry.name.toLowerCase().startsWith(lowerQuery) ||
      entry.name.normalize("NFC").toLowerCase().startsWith(lowerNormalizedQuery),
  );
  const [first, ...rest] = prefixEntries;
  if (first === undefined) return null;
  if (rest.length === 0) return { name: first.name, isComplete: true };
  const rawName = sharedNamePrefix(prefixEntries, lowerQuery, (entryName) => entryName);
  if (rawName !== null) return { name: rawName, isComplete: false };
  // A shared accented prefix spelled decomposed (macOS) and composed has no raw match;
  // compare composed forms, which must still extend the composed query.
  const composedName = sharedNamePrefix(prefixEntries, lowerNormalizedQuery, (entryName) =>
    entryName.normalize("NFC"),
  );
  return composedName?.toLowerCase().startsWith(lowerNormalizedQuery)
    ? { name: composedName, isComplete: false }
    : null;
}

function sharedNamePrefix(
  entries: ReadonlyArray<DirectoryBrowseEntry>,
  lowerQuery: string,
  spell: (name: string) => string,
): string | null {
  const [first, ...rest] = entries;
  if (first === undefined) return null;
  let prefix = Array.from(spell(first.name));
  for (const entry of rest) {
    const characters = Array.from(spell(entry.name));
    let length = 0;
    while (
      length < prefix.length &&
      prefix[length]?.toLowerCase() === characters[length]?.toLowerCase()
    )
      length += 1;
    prefix = prefix.slice(0, length);
    if (prefix.length === 0) return null;
  }
  const name = prefix.join("");
  const lowerName = name.toLowerCase();
  return lowerName.length > lowerQuery.length &&
    entries.every((entry) => spell(entry.name).toLowerCase().startsWith(lowerName))
    ? name
    : null;
}
