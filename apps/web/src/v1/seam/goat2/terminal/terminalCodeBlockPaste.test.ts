import { beforeEach, describe, expect, it, vi } from "vitest";

const state = vi.hoisted(() => ({ beside: null as null | { handle: { isBracketedPaste: () => boolean; sendInput: (d: string) => boolean; focus: () => void } }, sent: [] as string[], toasts: [] as string[] }));
vi.mock("./terminalSurfaces.ts", () => ({ adjacentTerminalFor: () => state.beside }));
vi.mock("../../../components/ui/toast.tsx", () => ({ toastManager: { add: (t: { type: string }) => state.toasts.push(t.type) } }));
vi.mock("../../../../i18n/index.ts", () => ({ webT: (key: string) => key }));

import { pasteCodeBlockBesideChat } from "./terminalCodeBlockPaste.ts";

function terminal(bracketed: boolean, accepts = true) {
  return { handle: { isBracketedPaste: () => bracketed, sendInput: (d: string) => { if (accepts) state.sent.push(d); return accepts; }, focus: vi.fn() } };
}

beforeEach(() => { state.beside = null; state.sent = []; state.toasts = []; });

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
});
