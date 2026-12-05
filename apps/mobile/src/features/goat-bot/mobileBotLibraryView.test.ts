import { expect, it } from "vite-plus/test";

import {
  filterMobileLibraryFiles,
  mobileLibraryFileIsMedia,
  mobileLibraryGroups,
  mobileLibraryPeriod,
} from "./mobileBotLibraryView";

const at = (year: number, month: number, day: number, hour = 12) =>
  new Date(year, month - 1, day, hour).toISOString();
const NOW = new Date(2026, 10, 8, 12).getTime();
const file = (relativePath: string, modifiedAt = at(2026, 11, 8)) => ({
  relativePath,
  modifiedAt,
  size: 1,
});

it("tells media from other files by name", () => {
  expect(mobileLibraryFileIsMedia("shots/home.PNG")).toBe(true);
  expect(mobileLibraryFileIsMedia("clip.mov")).toBe(true);
  expect(mobileLibraryFileIsMedia("voice.m4a")).toBe(true);
  expect(mobileLibraryFileIsMedia("report.md")).toBe(false);
  expect(mobileLibraryFileIsMedia("png")).toBe(false);
});

it("filters by pill and by a search of the path, order kept", () => {
  const files = [file("a/report.md"), file("shots/home.png"), file("notes/plan.txt")];
  expect(filterMobileLibraryFiles(files, "all", "").map((f) => f.relativePath)).toEqual([
    "a/report.md",
    "shots/home.png",
    "notes/plan.txt",
  ]);
  expect(filterMobileLibraryFiles(files, "media", "").map((f) => f.relativePath)).toEqual([
    "shots/home.png",
  ]);
  expect(filterMobileLibraryFiles(files, "files", "").map((f) => f.relativePath)).toEqual([
    "a/report.md",
    "notes/plan.txt",
  ]);
  expect(filterMobileLibraryFiles(files, "all", "  NOTES ").map((f) => f.relativePath)).toEqual([
    "notes/plan.txt",
  ]);
  expect(filterMobileLibraryFiles(files, "media", "report")).toEqual([]);
});

it("puts a file under Today, This week or Older by local calendar day", () => {
  expect(mobileLibraryPeriod(at(2026, 11, 8, 0), NOW)).toBe("today");
  expect(mobileLibraryPeriod(at(2026, 11, 7, 23), NOW)).toBe("week");
  expect(mobileLibraryPeriod(at(2026, 11, 2), NOW)).toBe("week");
  expect(mobileLibraryPeriod(at(2026, 11, 1), NOW)).toBe("older");
  expect(mobileLibraryPeriod("not a date", NOW)).toBe("older");
});

it("groups the first page and counts what Show more adds", () => {
  const files = [
    file("today.md", at(2026, 11, 8)),
    file("monday.md", at(2026, 11, 3)),
    file("old-1.md", at(2026, 10, 1)),
    file("old-2.md", at(2026, 9, 1)),
  ];
  const first = mobileLibraryGroups(files, NOW, 3);
  expect(first.groups.map((group) => [group.label, group.files.length])).toEqual([
    ["Today", 1],
    ["This week", 1],
    ["Older", 1],
  ]);
  expect(first.hidden).toBe(1);
  expect(mobileLibraryGroups(files, NOW, 20).hidden).toBe(0);
});
