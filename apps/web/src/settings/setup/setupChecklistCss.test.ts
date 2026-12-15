// The setup checklist dialog is an L3 overlay: its shadow is the shared dialog token (app.css --goat2-shadow-dialog, with
// a Light and a Dark value), never a literal that stays the Light shadow in Dark (P2-I18N, DESIGN.md tokens).
import { readFileSync } from "node:fs";
import { expect, it } from "vitest";

it("draws the setup checklist dialog's shadow from the dialog token", () => {
  const css = readFileSync(new URL("./setupChecklist.css", import.meta.url), "utf8");
  const dialog = /\.goat2-setup-dialog\s*\{([^}]*)\}/.exec(css)?.[1] ?? "";
  expect(dialog).toMatch(/box-shadow:\s*var\(--goat2-shadow-dialog\);/);
  expect(css).not.toMatch(/box-shadow:[^;]*rgba?\(/);
});
