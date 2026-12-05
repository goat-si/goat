/** The Library's filter pills: every file, pictures, video and sound, or everything else. */
export type MobileLibraryFilter = "all" | "media" | "files";

export const MOBILE_LIBRARY_FILTERS: ReadonlyArray<{
  readonly id: MobileLibraryFilter;
  readonly label: string;
}> = [
  { id: "all", label: "All" },
  { id: "media", label: "Media" },
  { id: "files", label: "Files" },
];

/** Files listed before Show more; each press shows this many more. */
export const MOBILE_LIBRARY_PAGE = 20;

// The listing names files only, so their kind is read from the name, as the reply cards do.
const MEDIA =
  /\.(png|jpe?g|gif|webp|heic|heif|avif|svg|bmp|tiff?|mp4|mov|m4v|webm|mkv|avi|mp3|m4a|wav|aac|flac|ogg|opus)$/i;

export const mobileLibraryFileIsMedia = (relativePath: string) => MEDIA.test(relativePath);

/** The files a search and a pill leave, newest first as listed; the search matches the path. */
export function filterMobileLibraryFiles<File extends { readonly relativePath: string }>(
  files: ReadonlyArray<File>,
  filter: MobileLibraryFilter,
  query: string,
): ReadonlyArray<File> {
  const needle = query.trim().toLocaleLowerCase();
  return files.filter(
    (file) =>
      (filter === "all" || mobileLibraryFileIsMedia(file.relativePath) === (filter === "media")) &&
      (needle === "" || file.relativePath.toLocaleLowerCase().includes(needle)),
  );
}

export type MobileLibraryPeriod = "today" | "week" | "older";

const PERIOD_LABELS: Readonly<Record<MobileLibraryPeriod, string>> = {
  today: "Today",
  week: "This week",
  older: "Older",
};

const DAY_MS = 24 * 60 * 60 * 1000;

function localMidnight(ms: number): number {
  const day = new Date(ms);
  day.setHours(0, 0, 0, 0);
  return day.getTime();
}

/** Today, the six local calendar days before it, or anything earlier (or unreadable). */
export function mobileLibraryPeriod(modifiedAt: string, nowMs: number): MobileLibraryPeriod {
  const at = Date.parse(modifiedAt);
  if (!Number.isFinite(at)) return "older";
  const days = Math.round((localMidnight(nowMs) - localMidnight(at)) / DAY_MS);
  if (days <= 0) return "today";
  return days <= 6 ? "week" : "older";
}

/**
 * The first `limit` files under Today, This week and Older, order kept, and how many files
 * Show more would add.
 */
export function mobileLibraryGroups<File extends { readonly modifiedAt: string }>(
  files: ReadonlyArray<File>,
  nowMs: number,
  limit: number,
): {
  readonly groups: ReadonlyArray<{
    readonly key: MobileLibraryPeriod;
    readonly label: string;
    readonly files: ReadonlyArray<File>;
  }>;
  readonly hidden: number;
} {
  const groups = new Map<MobileLibraryPeriod, File[]>();
  for (const file of files.slice(0, limit)) {
    const key = mobileLibraryPeriod(file.modifiedAt, nowMs);
    groups.set(key, [...(groups.get(key) ?? []), file]);
  }
  return {
    groups: (["today", "week", "older"] as const).flatMap((key) => {
      const shown = groups.get(key);
      return shown === undefined ? [] : [{ key, label: PERIOD_LABELS[key], files: shown }];
    }),
    hidden: Math.max(0, files.length - limit),
  };
}
