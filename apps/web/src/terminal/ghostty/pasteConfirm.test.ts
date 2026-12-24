import type { PasteHazardReport } from "@goat2/client";
import { describe, expect, it, vi } from "vitest";
// First: it mocks the WASM URLs before the core loads.
import { createHarness } from "./test/surfaceHarness";
import { GhosttyTerminalCore } from "./core";
import type { GhosttyTerminalSurface, PasteChoice } from "./surface";

function paste(surface: GhosttyTerminalSurface, text: string) {
  surface.input.dispatchEvent(
    Object.assign(new Event("paste", { cancelable: true }), { clipboardData: { getData: () => text } }),
  );
}

async function setup(bracketed = true) {
  const harness = createHarness();
  const asked: { report: PasteHazardReport; answer: (choice: PasteChoice) => void }[] = [];
  const surface = await harness.create({
    confirmPaste: (report) => new Promise((answer) => asked.push({ report, answer })),
  });
  const mode = vi.spyOn(GhosttyTerminalCore.prototype, "isBracketedPaste").mockReturnValue(bracketed);
  const sent = () => harness.onData.mock.calls.map(([data]) => String(data)).join("");
  const settle = () => vi.advanceTimersByTimeAsync(20);
  return { surface, asked, mode, sent, settle };
}

describe("a hazardous paste", () => {
  it("sends a clean paste without asking", async () => {
    const { surface, asked, sent, settle } = await setup();
    paste(surface, "one\ntwo");
    await settle();
    expect(asked).toHaveLength(0);
    expect(sent()).toContain("two");
  });

  it.each([
    ["nul_byte", "a\0b", true],
    ["bracketed_paste_escape", "a\x1b[201~b", true],
    ["dangerous_control", "a\x03b", true],
    ["multiline_unbracketed", "a\nb", false],
    ["large_payload", "x".repeat(16_384), true],
  ] as const)("asks about %s and sends nothing when cancelled", async (kind, text, bracketed) => {
    const { surface, asked, sent, settle } = await setup(bracketed);
    paste(surface, text);
    await settle();
    expect(asked[0]?.report.hazards).toContain(kind);
    expect(sent()).toBe("");
    asked[0]?.answer("cancel");
    await settle();
    expect(sent()).toBe("");
  });

  it("sends the cleaned text when asked to", async () => {
    const { surface, asked, sent, settle } = await setup();
    paste(surface, "ls\x1b[201~\x03 -la");
    asked[0]?.answer("sanitize");
    await settle();
    expect(sent()).toContain("ls -la");
  });

  it("sends the text once confirmed", async () => {
    const { surface, asked, sent, settle } = await setup(false);
    paste(surface, "a\nb");
    asked[0]?.answer("paste");
    await settle();
    expect(sent()).toMatch(/^a[\r\n]b$/);
  });

  it("asks again when the program left bracketed paste while the question was open", async () => {
    const { surface, asked, mode, sent, settle } = await setup();
    paste(surface, "a\0\nb");
    mode.mockReturnValue(false);
    asked[0]?.answer("sanitize");
    await settle();
    expect(sent()).toBe("");
    expect(asked[1]?.report.hazards).toEqual(["multiline_unbracketed"]);
    asked[1]?.answer("cancel");
    await settle();
    expect(sent()).toBe("");
  });

  it("drops an accepted paste when input was blocked, another paste came, or the terminal closed", async () => {
    const { surface, asked, sent, settle } = await setup();
    paste(surface, "a\0");
    surface.setInputBlocked(true);
    asked[0]?.answer("paste");
    await settle();
    surface.setInputBlocked(false);
    paste(surface, "b\0");
    paste(surface, "c\0");
    asked[1]?.answer("paste");
    await settle();
    expect(sent()).toBe("");
    surface.dispose();
    asked[2]?.answer("paste");
    await settle();
    expect(sent()).toBe("");
  });
});
