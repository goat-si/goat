// Moved from packages/v1 client-runtime state/filesystem.ts (Cut 2B): filtering a directory listing as the person
// types, shell-style Tab completion, and the guard that drops a navigation a newer one replaced. Shared by the web
// palette's folder browser and the phone; any entry with a name fits (v1 and GOAT 2 browse entries both do).
import { scoreQueryMatch } from "./searchRanking.ts";

/** The one field of a directory entry these helpers read. */
export interface BrowseEntryName {
  readonly name: string;
}

export function filterFilesystemBrowseEntries<Entry extends BrowseEntryName>(
  entries: ReadonlyArray<Entry>,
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
  visibleEntries: ReadonlyArray<BrowseEntryName>,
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
  entries: ReadonlyArray<BrowseEntryName>,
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

export function createBrowseNavigationCoordinator() {
  let generation = 0;

  return {
    invalidate: () => {
      generation += 1;
    },
    run: async (load: () => Promise<void>, commit: () => void) => {
      const navigationGeneration = ++generation;
      await load();
      if (navigationGeneration !== generation) {
        return false;
      }
      commit();
      return true;
    },
  };
}
