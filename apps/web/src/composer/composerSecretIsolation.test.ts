// discipline-allow: test-bloat-ratio also covers composerSendCheck.ts and composerSecretSite.ts, which have no test file of their own
import { describe, expect, it, vi } from "vitest";
import { findComposerSecrets, formatMaskedSecretPreview, isSafeSecretName } from "./composerSecretIsolation.ts";
import { normalizeComposerSecretScope, threadKeyForSecretScope } from "./composerSecretScope.ts";
import { readSite } from "./composerSecretSite.ts";
import { beginShieldCheck, dropSecretShield, replaceComposerSecrets } from "./composerSecretShield.ts";

const OPENAI = "sk-proj-1234567890abcdef9876";
const GITHUB = "ghp_1234567890abcdefghij432100";
const GOOGLE = "AIzaSyD1234567890abcdef1234567890abcd77";
const AWS = "AKIAIOSFODNN7EXAMPLE";

it("finds known keys in env lines, JSON, headers and links, and leaves the text around them", () => {
  const text = ["OPENAI_API_KEY=" + OPENAI, '{"token":"' + GITHUB + '"}', 'curl -H "Authorization: Bearer ' + OPENAI + '" https://example.com?key=' + GOOGLE, "AWS=" + AWS].join("\n");
  const matches = findComposerSecrets(text);
  expect(matches.map((match) => match.rawValue)).toEqual([OPENAI, GITHUB, OPENAI, GOOGLE, AWS]);
  expect(matches[2]?.suggestedName).toBe(matches[0]?.suggestedName);
  expect(replaceComposerSecrets(text, matches, () => "#")).toBe('OPENAI_API_KEY=#\n{"token":"#"}\ncurl -H "Authorization: Bearer #" https://example.com?key=#\nAWS=#');
});

it("takes no guess at a value that has no known key shape", () => {
  for (const text of ["d=[1, 2, 3]", "DB_PASSWORD=hunter2-hunter2-hunter2", "const token = getToken()", "class sk-button-primary-large-rounded"]) {
    expect(findComposerSecrets(text), text).toEqual([]);
  }
});

it("shows no inner part of a key and nothing of a private key", () => {
  expect(formatMaskedSecretPreview(OPENAI, "openai-style-key")).toBe("sk-••••9876");
  expect(formatMaskedSecretPreview("-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----", "pem-private-key-block")).toBe("PEM •••• KEY");
  expect(formatMaskedSecretPreview("short", "bearer-auth")).toBe("••••••••");
});

it("takes a name only when it gives nothing of the value away", () => {
  expect(isSafeSecretName("DEPLOY", ["correct-horse-battery"])).toBe(true);
  for (const name of ["correct-horse-battery", "horse-battery", "X_correct-horse-battery"]) expect(isSafeSecretName(name, ["correct-horse-battery"]), name).toBe(false);
});

it("knows the thread of each composer, and that a bot, an edit and a new thread have none", () => {
  const thread = (identity: string | null) => threadKeyForSecretScope(normalizeComposerSecretScope(identity, "i"));
  expect(["thread:thr_1:draft", "side:thr_2:draft"].map(thread)).toEqual(["thr_1", "thr_2"]);
  expect(["bot:b1:draft", "thread:thr_1:msg_9", "thread:new:draft", null].map(thread)).toEqual([null, null, null, null]);
});

it("forgets a paste that is still being checked when its composer closes", () => {
  const [closed, open] = [beginShieldCheck("draft:a"), beginShieldCheck("draft:b")];
  dropSecretShield("draft:a");
  expect([closed(), open()]).toEqual([false, true]);
});

it("puts a paste into no other thread when the person moves on during the first check", async () => {
  for (const moved of [false, true]) {
    vi.resetModules();
    const { handleComposerEditorPaste } = await import("./composerPasteDispatch.ts");
    const insertText = vi.fn();
    const view = { isDestroyed: false, dispatch: () => {}, focus: () => {}, state: { doc: { textContent: "" }, selection: { from: 0, to: 0, $from: { depth: 0 } }, schema: { nodes: {} }, tr: { insertText } } };
    const clipboardData = { getData: (kind: string) => (kind === "text/plain" ? "a note about task-list" : ""), files: [], items: [], types: ["text/plain"] };
    let secretScopeKey = "draft:a";
    const callbacks = () => ({ disabled: false, hasChipExtensions: false, hostClient: null, secretScopeKey });
    expect(handleComposerEditorPaste(view as never, { clipboardData, preventDefault: () => {} } as never, {} as never, callbacks, false)).toBe(true);
    if (moved) secretScopeKey = "draft:b";
    await vi.dynamicImportSettled();
    expect(insertText).toHaveBeenCalledTimes(moved ? 0 : 1);
  }
});

it("finds a key that is split and one that is glued to a word in the same text, at their real places", () => {
  const split = GITHUB.slice(0, 8) + "\u200B" + GITHUB.slice(8);
  const text = "token\u200B" + OPENAI + " and " + split + " with \u0645\u200C\u06CC";
  const matches = findComposerSecrets(text);
  expect(matches.map((match) => match.rawValue)).toEqual([OPENAI, GITHUB]);
  expect(replaceComposerSecrets(text, matches, () => "#")).toBe("token\u200B# and # with \u0645\u200C\u06CC");
});

it("takes a quoted private key as a whole", () => {
  const key = "> -----BEGIN PRIVATE KEY-----\n> " + "MIIEvQIBADANBgkqhkiG9w0BAQEF".repeat(2) + "\n> c2hvcnQ=\n> -----END PRIVATE KEY-----";
  const text = "see\n" + key + "\nthanks";
  expect(replaceComposerSecrets(text, findComposerSecrets(text), () => "#")).toBe("see\n> #\nthanks");
  const shortEnd = key.replace("c2hvcnQ=", "abcdefghijkl");
  expect(replaceComposerSecrets(shortEnd, findComposerSecrets(shortEnd), () => "#")).toBe("> #");
  const cut = "-----BEGIN PRIVATE KEY----- is how it starts\nthanks";
  expect(replaceComposerSecrets(cut, findComposerSecrets(cut), () => "#")).toBe("# is how it starts\nthanks");
});

it("leaves no line of a private key behind, whatever stands around its lines", () => {
  const body = ["MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQ" + "C7VJTUt9Us8c", "KjMzEfYyjiWA4R4ieXPMvSoXDCNMX6KbNvBGgZiqwwx1aHZxSMkNFyC4YXkBsmFf", "c2hvcnRlbmRvZmtleQ", "abcdefghijkl"];
  const [begin, end] = ["-----BEGIN PRIVATE KEY-----", "-----END PRIVATE KEY-----"];
  const each = (wrap: (line: string) => string) => [begin, ...body, end].map(wrap).join("\n");
  const forms = { removed: each((line) => "-" + line), added: each((line) => "+" + line), comment: each((line) => "# " + line), list: each((line) => "* " + line), numbered: each((line) => "1: " + line), table: each((line) => "| " + line), code: each((line) => '"' + line + '\\n" +'), hidden: each((line) => "\u200B" + line), version: [begin, "> Version: GnuPG v2", ">", ...body, end].join("\n") };
  for (const [form, key] of Object.entries(forms)) {
    const left = replaceComposerSecrets("see " + key + "\nthanks", findComposerSecrets("see " + key + "\nthanks"), () => "#");
    expect(body.filter((line) => left.includes(line)), form).toEqual([]);
    expect(left, form).toMatch(/^see .*#.*\nthanks$/);
    const cut = key.slice(0, key.indexOf(body[3]!));
    expect(body.filter((line) => replaceComposerSecrets(cut, findComposerSecrets(cut), () => "#").includes(line)), form + ", cut").toEqual([]);
  }
  for (const foreign of ["# generated today", "7", "<br>", "MessageID: abc", "[snip]", '"\\n" +']) {
    const cut = [begin, foreign, body[0], foreign, body[1]].join("\n");
    expect(replaceComposerSecrets(cut, findComposerSecrets(cut), () => "#"), foreign).toBe("#");
  }
  const columns = [begin + " | -----BEGIN CERTIFICATE-----", ...body.map((line) => line + " | " + "Q".repeat(64)), end + " | -----END CERTIFICATE-----"].join("\n");
  expect(body.filter((line) => replaceComposerSecrets(columns, findComposerSecrets(columns), () => "#").includes(line))).toEqual([]);
  const armor = [begin, ...Array.from({ length: 6 }, (_, index) => "Comment: line " + index), "", ...body.slice(0, 2)].join("\n");
  expect(replaceComposerSecrets(armor, findComposerSecrets(armor), () => "#")).toBe("#");
  // A certificate beside the key that is shorter than it, on either side.
  const cells = (index: number, line: string) => (index < 1 ? "Q".repeat(64) : index === 1 ? "-----END CERTIFICATE-----" : "") + " | " + line;
  const left = ["-----BEGIN CERTIFICATE----- | " + begin, ...body.map((line, index) => cells(index, line)), " | " + end].join("\n");
  const right = left.split("\n").map((line) => line.split(" | ").toReversed().join(" | ")).join("\n");
  for (const table of [left, right]) expect(body.filter((line) => replaceComposerSecrets(table, findComposerSecrets(table), () => "#").includes(line)), table).toEqual([]);
  const pem = [begin, ...body, end];
  const cert = ["-----BEGIN CERTIFICATE-----", "Q".repeat(64), "-----END CERTIFICATE-----"];
  const rows = (cells: (index: number) => ReadonlyArray<string>) => pem.map((_, index) => cells(index).join(" | ")).join("\n");
  for (const table of [
    rows((index) => ["", pem[index]!.padEnd(64), (cert[index] ?? "").padEnd(64), ""]),
    rows((index) => [pem[index]!, cert[index] ?? "", cert[index] ?? ""]),
    rows((index) => [pem[index]!, index === 0 ? cert[0] + " (leaf)" : (cert[index] ?? "")]),
    rows((index) => [pem[index]!, cert[index - 1] ?? ""]),
    rows((index) => [cert[index % 3]!, pem[index]!]),
    [begin, "this is my key", ...body.flatMap((line) => line.match(/.{1,24}/g)!.map((part) => "> " + part + " | note")), end].join("\n"),
  ]) expect(body.filter((line) => replaceComposerSecrets(table, findComposerSecrets(table), () => "#").includes(line.slice(0, 12))), table).toEqual([]);
  const grouped = [begin, ...body.slice(0, 2).map((line) => line.match(/.{1,8}/g)!.join(" ")), "abcdefgh ijklmnop qrstuvwx", end].join("\n");
  expect(replaceComposerSecrets(grouped, findComposerSecrets(grouped), () => "#")).toBe("#");
  // Quoted, in a diff or with a note, only the BEGIN line matches the rule for a whole key.
  for (const [mark, size, note] of [["> ", 4, ""], ["+", 8, ""], ["> ", 12, " | note"]] as const) {
    const quoted = [begin, ...body.map((line) => line.match(new RegExp(".{1," + size + "}", "g"))!.join(" ") + note), "abcd efgh ijkl mnop", end].map((line) => mark + line).join("\n");
    expect(replaceComposerSecrets(quoted, findComposerSecrets(quoted), () => "#"), mark + size).toBe(mark + "#");
  }
  const remark = [begin, ...body.slice(0, 2), "# this is the last part", "bGFzdA", end].join("\n");
  expect(replaceComposerSecrets(remark, findComposerSecrets(remark), () => "#")).toBe("#");
  for (const between of ["Please fix the bug and add ten tests", "\uD14C\uC2A4\uD2B8\uB97C \uC5F4 \uAC1C\uB9CC \uB354 \uCD94\uAC00\uD574 \uC8FC\uC138\uC694", "\u8BF7\u4FEE\u590D\u767B\u5F55\u95EE\u9898\u5E76\u6DFB\u52A0\u6D4B\u8BD5"].flatMap((words) => [words + ".", words])) {
    const mention = begin + " " + between + " " + end;
    expect(replaceComposerSecrets(mention, findComposerSecrets(mention), () => "#")).toBe(mention.replace(begin, "#"));
  }
  const fields = JSON.stringify({ a: begin, note: "please keep this sentence here", b: begin + "\n" + body[0] });
  expect(replaceComposerSecrets(fields, findComposerSecrets(fields), () => "#")).toContain("please keep this sentence here");
  const oneLine = begin + " " + body[0] + " thanks";
  expect(replaceComposerSecrets(oneLine, findComposerSecrets(oneLine), () => "#")).toBe("# thanks");
});

it("stores a site as the host compares it, and nothing that can never match", () => {
  expect(["", " API.Example.com/v1?x=1 ", "https://git.example.com:8443", "https://b\u00FCcher.example"].map(readSite)).toEqual(["", "api.example.com", "https://git.example.com:8443", "xn--bcher-kva.example"]);
  for (const typed of ["*.example.com", "1234", "10.0.0.1", "[::1]", "localhost", "https:/a.com", "http://a.example.com", "https://me:pw@a.example.com", "two words", "a.", "a..example.com", "example.com."]) expect(readSite(typed), typed).toBeNull();
});

describe("a message sent while the detector loads", () => {
  const setup = async () => {
    vi.resetModules();
    const { holdText } = await import("./composerSendCheck.ts");
    const { dropSecretShield: drop } = await import("./composerSecretShield.ts");
    let text = "a task-list";
    return { drop, hold: (send: () => void) => holdText("draft:a", () => text, send), write: (next: string) => { text = next; } };
  };

  it("goes out once, the way that was asked for last", async () => {
    const { hold } = await setup();
    const [first, last] = [vi.fn(), vi.fn()];
    expect([hold(first), hold(last)]).toEqual([true, true]);
    await vi.dynamicImportSettled();
    expect([first.mock.calls.length, last.mock.calls.length]).toEqual([0, 1]);
    expect(hold(last)).toBe(false);
  });

  it("is asked about all the same when it has a key", async () => {
    const { hold, write } = await setup();
    const send = vi.fn();
    write("use " + GITHUB);
    expect(hold(send)).toBe(true);
    await vi.dynamicImportSettled();
    expect([send.mock.calls.length, hold(send)]).toEqual([0, true]);
  });

  it("goes out after the person left and came back, or after an earlier one was sent unchecked", async () => {
    for (const before of ["left", "unchecked"]) {
      const { drop, hold, write } = await setup();
      const [first, second] = [vi.fn(), vi.fn()];
      vi.useFakeTimers();
      hold(first);
      if (before === "left") drop("draft:a");
      else vi.advanceTimersByTime(3_000);
      vi.useRealTimers();
      write("b task-list");
      hold(second);
      if (before === "unchecked") hold(second);
      await vi.dynamicImportSettled();
      expect([first.mock.calls.length, second.mock.calls.length], before).toEqual([before === "left" ? 0 : 1, 1]);
    }
  });

  it("stays when the person left or wrote on", async () => {
    for (const change of ["left", "wrote"]) {
      const { drop, hold, write } = await setup();
      const send = vi.fn();
      hold(send);
      if (change === "left") drop("draft:a");
      else write("a task-list and mo");
      await vi.dynamicImportSettled();
      expect(send, change).not.toHaveBeenCalled();
    }
  });

  it("is never stuck when the detector does not come", async () => {
    const { hold } = await setup();
    vi.useFakeTimers();
    const send = vi.fn(() => { expect(hold(send)).toBe(false); });
    hold(send);
    vi.advanceTimersByTime(3_000);
    expect(send).toHaveBeenCalledTimes(1);
    vi.useRealTimers();
    await vi.dynamicImportSettled();
    expect(send).toHaveBeenCalledTimes(1);
  });
});
