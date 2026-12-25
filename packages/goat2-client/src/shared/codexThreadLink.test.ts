import { describe, expect, it } from "vitest";
import { codexThreadLinkKey, threadKey } from "../threadIdentity.ts";
import { codexSessionOfHref, findPastedThreadLinks } from "./threadLinkPaste.ts";

const SESSION = "019a2b3c-4d5e-7f60-8a9b-0c1d2e3f4a5b";
const link = "codex://threads/" + SESSION;

describe("Codex app links", () => {
  it("reads only a link to a session", () => {
    expect(codexSessionOfHref(link.replace(SESSION, SESSION.toUpperCase()))).toBe(SESSION);
    for (const href of ["codex://threads/new", "codex://threads/" + SESSION + "/x", "codex://settings", "https://threads/" + SESSION]) {
      expect(codexSessionOfHref(href)).toBeNull();
    }
  });

  it("finds a pasted link, bare or labelled, and leaves other Codex links as text", () => {
    const text = "See " + link + ". And [Fix login](" + link + "), not codex://threads/new.";
    const found = findPastedThreadLinks(text);
    expect(found.map((f) => [text.slice(f.start, f.end), f.threadId, f.title])).toEqual([
      [link, "codex-" + SESSION, null],
      ["[Fix login](" + link + ")", "codex-" + SESSION, "Fix login"],
    ]);
    expect(found.every((f) => f.codexSession === SESSION && f.host === null)).toBe(true);
  });

  it("names the imported thread, else the one loaded thread on that session", () => {
    const studio = { nodeId: "studio" };
    const imported = { id: "codex-" + SESSION, machine: null };
    const running = { id: "thr_a", machine: null, engineRef: { driver: "codex" as const, id: SESSION } };
    const other = { id: "thr_b", machine: studio, engineRef: { driver: "codex" as const, id: SESSION } };
    expect(codexThreadLinkKey({ [imported.id]: imported, thr_a: running }, SESSION, null)).toBe(imported.id);
    expect(codexThreadLinkKey({ thr_a: running }, SESSION, null)).toBe("thr_a");
    expect(codexThreadLinkKey({ [threadKey("thr_b", studio)]: other }, SESSION, null)).toBe(threadKey("thr_b", studio));
    expect(codexThreadLinkKey({ thr_a: running, [threadKey("thr_b", studio)]: other }, SESSION, null)).toBeNull();
    expect(codexThreadLinkKey({ thr_c: { id: "thr_c", engineRef: { driver: "claudeAgent", id: SESSION } } }, SESSION, null)).toBeNull();
  });
});
