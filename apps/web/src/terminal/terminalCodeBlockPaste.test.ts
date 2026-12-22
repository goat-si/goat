import { beforeEach, describe, expect, it, vi } from "vitest";

const state = vi.hoisted(() => ({ beside: null as null | { handle: { isBracketedPaste: () => boolean; sendInput: (d: string) => boolean; confirmPaste: () => Promise<string>; focus: () => void } }, choice: "paste", asked: 0, sent: [] as string[], toasts: [] as string[] }));
vi.mock("./terminalSurfaces.ts", () => ({ adjacentTerminalFor: () => state.beside }));
vi.mock("../components/ui/toast.tsx", () => ({ toastManager: { add: (t: { type: string }) => state.toasts.push(t.type) } }));
vi.mock("../i18n/index.ts", () => ({ webT: (key: string) => key }));

import { pasteCodeBlockBesideChat } from "./terminalCodeBlockPaste.ts";

function terminal(bracketed: boolean, accepts = true) {
  return { handle: { isBracketedPaste: () => bracketed, sendInput: (d: string) => { if (accepts) state.sent.push(d); return accepts; }, confirmPaste: async () => { state.asked += 1; return state.choice; }, focus: vi.fn() } };
}

beforeEach(() => { state.beside = null; state.sent = []; state.toasts = []; state.choice = "paste"; state.asked = 0; });

describe("pasteCodeBlockBesideChat", () => {
  it("hands back to the run path only when no terminal is shown beside the chat", () => {
    expect(pasteCodeBlockBesideChat("t", "ls\n")).toBe("no_terminal");
    expect(state.sent).toEqual([]);
  });

  it("pastes bracketed without a carriage return when the program asked for it", () => {
    state.beside = terminal(true);
    expect(pasteCodeBlockBesideChat("t", "make\nmake test\n")).toBe("pasted");
    expect(state.sent).toEqual(["\x1b[200~make\nmake test\x1b[201~"]);
    expect(state.sent.join("")).not.toContain("\r");
  });

  it("fails closed: a multi-line block without bracketed paste, or a terminal that takes no input, sends nothing and never runs", () => {
    state.beside = terminal(false);
    expect(pasteCodeBlockBesideChat("t", "a\nb\n")).toBe("refused");
    state.beside = terminal(true, false);
    expect(pasteCodeBlockBesideChat("t", "ls\n")).toBe("refused");
    expect(state.sent).toEqual([]);
    expect(state.toasts).toEqual(["error", "error"]);
  });

  it("asks before a large block and sends it only once confirmed", async () => {
    state.beside = terminal(true);
    state.choice = "cancel";
    expect(pasteCodeBlockBesideChat("t", "x".repeat(20_000))).toBe("asked");
    await Promise.resolve();
    expect(state).toMatchObject({ asked: 1, sent: [], toasts: [] });
    state.choice = "paste";
    expect(pasteCodeBlockBesideChat("t", "x".repeat(20_000))).toBe("asked");
    await vi.waitFor(() => expect(state.sent).toHaveLength(1));
    expect(state.sent[0]).toMatch(/^\x1b\[200~x+\x1b\[201~$/);
  });
});
