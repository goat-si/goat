import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { collectComposerContextReferences } from "@goat2/shared/composerContextReferences";
import { describe, expect, it } from "vite-plus/test";

import { chipPastedThreadLinks, insertedRange } from "./pastedThreadChips";

const env = EnvironmentId.make("env-hub");
const shells = [
  { environmentId: env, id: ThreadId.make("thr_local"), title: "Fix login" },
  { environmentId: env, id: ThreadId.make("goat2-remote:node-cc05:thr_wave"), title: "Wave F" },
];
const chip = (previousText: string, text: string) =>
  chipPastedThreadLinks({ previousText, text, environmentId: env, contextThreadId: null, shells });

describe("chipPastedThreadLinks", () => {
  it("turns pasted links into thread references with records, on this machine and a relayed one", () => {
    const pasted = "see [x](goat-thread://v1/thr_local) and [Thread: W](thread:node-cc05:thr_wave) ";
    const result = chip("see ", pasted)!;
    expect(result.records.map((record) => [record.threadId, record.title])).toEqual([
      ["thr_local", "Fix login"],
      ["goat2-remote:node-cc05:thr_wave", "Wave F"],
    ]);
    expect(result.text).not.toContain("goat-thread://");
    expect(collectComposerContextReferences(result.text).map((reference) => reference.label)).toEqual([
      "Fix login",
      "Wave F",
    ]);
    expect(result.caret).toBe(result.text.length);
  });

  it("finds the relayed thread a bare GOAT link names and keeps an unknown one by its short id", () => {
    expect(chip("", "goat-thread://v1/thr_wave")?.records[0]?.threadId).toBe("goat2-remote:node-cc05:thr_wave");
    expect(chip("", "goat-thread://v1/thr_1f277bfd6711ee970a91b46f00fc8dbf")?.records[0]?.title).toBe("thr_1f27…8dbf");
  });

  it("leaves typed characters and links outside the edit alone", () => {
    expect(chip("goat-thread://v1/thr_loca", "goat-thread://v1/thr_local")).toBeNull();
    expect(chip("goat-thread://v1/thr_local", "goat-thread://v1/thr_local and more")).toBeNull();
    expect(chip("", "plain text")).toBeNull();
  });
});

describe("insertedRange", () => {
  it("names the inserted span", () => {
    expect(insertedRange("ab", "aXYb")).toEqual({ start: 1, end: 3 });
    expect(insertedRange("", "abc")).toEqual({ start: 0, end: 3 });
  });
});
