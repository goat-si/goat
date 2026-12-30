import { describe, expect, it } from "vitest";
import { parseGenUiCard, validateGenUiRelativePath } from "./index.ts";

// Pinned in crates/goat2-contracts/src/genui/tests.rs too: neither suite can drop, edit or fork the
// shared vectors without failing both.
const CONFORMANCE_VECTORS_SHA256 = "6aacdcd8957cc78a13c9fa1bb8d0e597f82a321e1b453732dc47975252c0ae72";

interface ConformanceVectors {
  readonly text: ReadonlyArray<{ readonly text: string; readonly blocked: boolean }>;
  readonly paths: ReadonlyArray<{ readonly path: string; readonly ok: boolean }>;
  readonly whitespace: ReadonlyArray<number>;
}

// This package builds without Node types; the test runner provides them.
async function readVectorFile(name = "text_vectors.json"): Promise<string> {
  const fs = (await import("node:fs" as string)) as { readFileSync(path: object, encoding: "utf8"): string };
  const { URL } = globalThis as unknown as { URL: new (input: string, base: string) => object };
  const url = new URL(
    "../../../../crates/goat2-contracts/src/genui/" + name,
    (import.meta as unknown as { url: string }).url,
  );
  return fs.readFileSync(url, "utf8");
}

async function vectors(): Promise<ConformanceVectors> {
  return JSON.parse(await readVectorFile()) as ConformanceVectors;
}

const card = (title: string) =>
  parseGenUiCard(JSON.stringify({ version: 1, cardId: "vector", title, root: { type: "divider", id: "d1" } }));

const blockedByEgress = (title: string) => {
  const result = card(title);
  return !result.ok && result.code === "egress_or_script_blocked";
};

it("refuses a repeated identifier in one list, like Rust", async () => {
  const vectors = JSON.parse(await readVectorFile("unique_vectors.json")) as { name: string; code: string | null; root: object }[];
  const answers = vectors.map(({ name, root }) => {
    const result = parseGenUiCard(JSON.stringify({ version: 1, cardId: "c", root }));
    return [name, result.ok ? null : result.code];
  });
  expect(answers).toEqual(vectors.map(({ name, code }) => [name, code]));
});

describe("zero-egress parity with the Rust validator", () => {
  it("reads the pinned shared vector file", async () => {
    const crypto = (await import("node:crypto" as string)) as {
      createHash(algorithm: "sha256"): { update(data: string, encoding: "utf8"): { digest(encoding: "hex"): string } };
    };
    const raw = await readVectorFile();
    expect(crypto.createHash("sha256").update(raw, "utf8").digest("hex")).toBe(CONFORMANCE_VECTORS_SHA256);
    const parsed = JSON.parse(raw) as ConformanceVectors;
    expect([parsed.text.length, parsed.paths.length, parsed.whitespace.length]).toEqual([52, 12, 25]);
  });

  it("blocks and allows exactly the shared text vectors", async () => {
    const mismatches: string[] = [];
    for (const vector of (await vectors()).text) {
      const result = card(vector.text);
      const blocked = !result.ok && result.code === "egress_or_script_blocked";
      if (blocked !== vector.blocked || (!vector.blocked && !result.ok)) {
        mismatches.push(`${JSON.stringify(vector.text)} expected ${vector.blocked ? "blocked" : "allowed"}`);
      }
    }
    expect(mismatches).toEqual([]);
  });

  it("treats every Unicode White_Space scalar as a boundary before //", async () => {
    const mismatches: string[] = [];
    for (const scalar of (await vectors()).whitespace) {
      const ws = String.fromCodePoint(scalar);
      if (!blockedByEgress(`${ws}//evil.example`)) mismatches.push(`U+${scalar.toString(16)} not a boundary`);
      if (!card(`note${ws}// comment`).ok) mismatches.push(`U+${scalar.toString(16)} blocks a comment`);
    }
    expect(mismatches).toEqual([]);
  });

  it("accepts and refuses exactly the shared relative path vectors", async () => {
    const mismatches: string[] = [];
    for (const vector of (await vectors()).paths) {
      let ok = true;
      try {
        validateGenUiRelativePath(vector.path);
      } catch {
        ok = false;
      }
      if (ok !== vector.ok) mismatches.push(`${JSON.stringify(vector.path)} expected ${vector.ok ? "ok" : "refused"}`);
    }
    expect(mismatches).toEqual([]);
    // Lengths are UTF-8 bytes, like Rust.
    expect(() => validateGenUiRelativePath("\u00e9".repeat(256))).not.toThrow();
    expect(() => validateGenUiRelativePath("\u00e9".repeat(257))).toThrow();
  });

  it("counts text length in characters, like Rust", () => {
    expect(card("\u{1F642}".repeat(4096)).ok).toBe(true);
    const tooLong = card("\u{1F642}".repeat(4097));
    expect(tooLong.ok ? null : tooLong.code).toBe("string_too_long");
  });
});
