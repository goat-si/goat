import { beforeAll, describe, expect, it } from "vitest";
import { loadWebLocale, webT } from "../i18n/index.ts";
import { duration, localDuration } from "./format.ts";

const FROM = "2026-12-01T12:00:00Z";
const after = (seconds: number) => new Date(Date.parse(FROM) + seconds * 1000).toISOString();
const CASES: ReadonlyArray<readonly [seconds: number, english: string, korean: string]> = [
  [-5, "0s", "0초"],
  [45, "45s", "45초"],
  [180, "3m", "3분"],
  [252, "4m 12s", "4분 12초"],
  [7200, "2h 0m", "2시간 0분"],
  [7530, "2h 5m", "2시간 5분"],
];

describe("a duration", () => {
  beforeAll(() => loadWebLocale("ko"));
  it.each(CASES)("of %i seconds", (seconds, english, korean) => {
    expect(duration(FROM, after(seconds))).toBe(english);
    expect(localDuration(FROM, after(seconds), (key, vars) => webT(key, vars, "en"))).toBe(english);
    expect(localDuration(FROM, after(seconds), (key, vars) => webT(key, vars, "ko"))).toBe(korean);
  });
});
