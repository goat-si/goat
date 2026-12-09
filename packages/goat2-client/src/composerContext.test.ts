import type { ComposerContextRecord } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  CONTEXT_MENTION_ID_PATTERN,
  MAX_CONTEXT_FIELD_CHARS,
  MAX_CONTEXT_LABEL_CHARS,
  remoteThreadContextMachineNames,
  sanitizeContextField,
  sanitizeContextLabel,
  stripControlChars,
  truncateCodePoints,
} from "./composerContext.ts";

describe("composer context field rules", () => {
  it("strips C0, DEL and C1 controls and keeps everything else", () => {
    expect(stripControlChars("a\u0000b\u001fc\u007fd\u0085e\u009ff\u00a0g")).toBe("abcdef\u00a0g");
  });

  it("cuts by code points so a surrogate pair is never split", () => {
    expect(truncateCodePoints("😀😀😀", 2)).toBe("😀😀");
    expect(truncateCodePoints("ab", 5)).toBe("ab");
  });

  it("puts a label on one line, collapses whitespace and cuts it to the label limit", () => {
    expect(sanitizeContextLabel("  Fix\r\n the\t\tbug \u0007 now ")).toBe("Fix the bug now");
    expect(sanitizeContextLabel(" \n\t ")).toBeUndefined();
    expect(sanitizeContextLabel(42)).toBeUndefined();
    const long = "😀".repeat(MAX_CONTEXT_LABEL_CHARS + 5);
    expect(Array.from(sanitizeContextLabel(long) ?? "")).toHaveLength(MAX_CONTEXT_LABEL_CHARS);
  });

  it("refuses an over-long field instead of cutting it to another id", () => {
    expect(sanitizeContextField("  tab-1\u0000 ")).toBe("tab-1");
    expect(sanitizeContextField("   ")).toBeUndefined();
    expect(sanitizeContextField(null)).toBeUndefined();
    expect(sanitizeContextField("x".repeat(MAX_CONTEXT_FIELD_CHARS))).toHaveLength(MAX_CONTEXT_FIELD_CHARS);
    expect(sanitizeContextField("x".repeat(MAX_CONTEXT_FIELD_CHARS + 1))).toBeUndefined();
    // Line breaks inside a field are controls and go; they never become spaces as in a label.
    expect(sanitizeContextField("a\nb")).toBe("ab");
  });

  it("allows only ASCII letters, digits, underscore and dash in mention ids", () => {
    expect(CONTEXT_MENTION_ID_PATTERN.test("tab_1-a")).toBe(true);
    expect(CONTEXT_MENTION_ID_PATTERN.test("tab 1")).toBe(false);
    expect(CONTEXT_MENTION_ID_PATTERN.test("")).toBe(false);
  });
});

describe("remoteThreadContextMachineNames", () => {
  const thread = (threadId: string, machine?: { nodeId: string; name: string }): ComposerContextRecord =>
    machine ? { kind: "thread", mentionId: `m-${threadId}`, threadId, machine } : { kind: "thread", mentionId: `m-${threadId}`, threadId };

  it("lists each remote thread's machine once, in mention order, by name or else node id", () => {
    const records: ComposerContextRecord[] = [
      thread("t1", { nodeId: "node-b", name: " Studio " }),
      { kind: "tab", mentionId: "m-tab", tabId: "tab-1" },
      thread("t2"),
      thread("t3", { nodeId: "node-a", name: "  " }),
      thread("t4", { nodeId: "node-c", name: "Studio" }),
    ];
    expect(remoteThreadContextMachineNames(records)).toEqual(["Studio", "node-a"]);
  });

  it("is empty without a remote thread mention", () => {
    expect(remoteThreadContextMachineNames([])).toEqual([]);
    expect(remoteThreadContextMachineNames([thread("t1"), { kind: "app", mentionId: "m-app", appBundleId: "com.example" }])).toEqual([]);
  });
});
