import { describe, expect, it } from "vitest";
import { diffLines } from "./lineDiff.ts";

const render = (oldText: string, newText: string) =>
  diffLines(oldText, newText).lines.map((l) => (l.kind === "same" ? " " : l.kind === "added" ? "+" : "-") + l.text).join("\n");

describe("diffLines", () => {
  it("keeps equal lines and marks changes", () => {
    expect(render("a\nb\nc\n", "a\nx\nc\n")).toBe(" a\n-b\n+x\n c");
  });
  it("handles additions at the ends and empty sides", () => {
    expect(render("", "a\nb")).toBe("+a\n+b");
    expect(render("a\nb", "")).toBe("-a\n-b");
    expect(render("b", "a\nb\nc")).toBe("+a\n b\n+c");
    expect(diffLines("", "").lines).toEqual([]);
  });
  it("counts and numbers lines on both sides", () => {
    const d = diffLines("one\ntwo\nthree", "one\nthree\nfour");
    expect([d.added, d.removed, d.tooLarge]).toEqual([1, 1, false]);
    expect(d.lines.at(-1)).toEqual({ kind: "added", text: "four", newLine: 3 });
    expect(d.lines[2]).toEqual({ kind: "same", text: "three", oldLine: 3, newLine: 2 });
  });
  it("reconstructs both texts from any edit script", () => {
    const oldText = Array.from({ length: 60 }, (_, i) => "line " + ((i * 7) % 13)).join("\n");
    const newText = Array.from({ length: 50 }, (_, i) => "line " + ((i * 5) % 11)).join("\n");
    const d = diffLines(oldText, newText);
    expect(d.lines.filter((l) => l.kind !== "added").map((l) => l.text).join("\n")).toBe(oldText);
    expect(d.lines.filter((l) => l.kind !== "removed").map((l) => l.text).join("\n")).toBe(newText);
  });
});
