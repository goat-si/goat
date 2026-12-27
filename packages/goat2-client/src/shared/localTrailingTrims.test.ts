import { describe, expect, it } from "vitest";
import { trimEndChars } from "./linearText.ts";
import { seededTextCases } from "./__tests__/seededTextCases.ts";
import { foldLatinDiacritics, isWindowsReservedFileName, newProjectFolderName } from "./path.ts";
import { deriveInstanceId } from "./providerInstanceIds.ts";

// The functions as they were before the trailing-run regexes became one-pass trims.
function originalNewProjectFolderName(name: string): string {
  const slug = foldLatinDiacritics(name)
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+/, "")
    .slice(0, 64)
    .replace(/-+$/, "");
  if (slug.length === 0) return "project";
  return isWindowsReservedFileName(slug) ? slug + "-project" : slug;
}

function originalDeriveInstanceId(driver: string, label: string): string {
  const slug = label
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "_")
    .replace(/^_+|_+$/g, "")
    .slice(0, 48);
  return slug ? driver + "_" + slug : "";
}

const FAVICON_TRAILING_SLASHES = /\/+$/u;

describe("local trailing-run trims", () => {
  const fixed = ["", "-", "---", "a-", "-a-", "Café Déjà vu", "con", "CON--", "  my  project  ", "__x__", "a/b//", "///", "é/", "💡/"];
  const seeded = seededTextCases(0x51ab7c13, ["a", "-", "_", " ", "/", "é", "Z", "1", "💡", "."]);

  it("newProjectFolderName matches the regex version", () => {
    for (const text of [...fixed, ...seeded]) expect(newProjectFolderName(text)).toBe(originalNewProjectFolderName(text));
  });

  it("deriveInstanceId matches the regex version", () => {
    for (const text of [...fixed, ...seeded]) expect(deriveInstanceId("codex", text)).toBe(originalDeriveInstanceId("codex", text));
  });

  it("the favicon base-name trim matches /\\/+$/u", () => {
    for (const text of [...fixed, ...seeded]) expect(trimEndChars(text, "/")).toBe(text.replace(FAVICON_TRAILING_SLASHES, ""));
  });

  it("visits each character once on 65,000-character runs", () => {
    for (const [text, set] of [["-".repeat(65_000) + "\u0001", "-"], ["/".repeat(65_000), "/"], ["_".repeat(65_000) + "x", "_"]] as const) {
      const meter = { steps: 0 };
      trimEndChars(text, set, meter);
      expect(meter.steps).toBeLessThanOrEqual(text.length + 1);
    }
    expect(newProjectFolderName("-".repeat(65_000) + "\u0001")).toBe(originalNewProjectFolderName("-".repeat(65_000) + "\u0001"));
    expect(deriveInstanceId("x", "_".repeat(65_000) + "\u0001")).toBe("");
  });
});
