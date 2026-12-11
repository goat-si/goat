import { describe, expect, it } from "vitest";
import ko from "../i18n/translations/ko/artifacts.json";

describe("artifact terminology", () => {
  it("uses 기기 consistently for machines in Korean", () => {
    expect(Object.entries(ko).filter(([, value]) => /머신|컴퓨터/.test(value))).toEqual([]);
  });
});
