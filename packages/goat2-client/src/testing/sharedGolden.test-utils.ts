// Reads the JSON vectors that this package and crates/goat2-client-core replay (scripts/client-parity-pairs.json), and
// checks every case. GOAT2_UPDATE_GOLDEN=1 rewrites the expected values from the TypeScript side; the Rust test of the
// same file must then pass without a change to the file. A case that records a difference (rustExpect) is never updated:
// when its TypeScript answer changes, the update stops and the case is edited by hand.

export type Json = null | boolean | number | string | readonly Json[] | { readonly [key: string]: Json };

export interface GoldenCase<Input = Json> {
  readonly name: string;
  readonly input: Input;
  readonly expect: Json;
  /** A recorded difference: what crates/goat2-client-core answers instead of `expect`. */
  readonly rustExpect?: Json;
  /** Why the two sides differ. Required with `rustExpect`. */
  readonly difference?: string;
}

export interface GoldenSections {
  readonly description: string;
  readonly sections: Readonly<Record<string, readonly GoldenCase[]>>;
}

interface NodeFs {
  readFileSync(path: object, encoding: "utf8"): string;
  writeFileSync(path: object, text: string): void;
}

/** A shared fixture under crates/goat2-client-core. This package builds without Node types; the tests run under Node. */
export async function openSharedGolden<T>(pathInCore: string): Promise<{ readonly value: T; readonly update: boolean; readonly write: (value: T) => void }> {
  const fs = (await import("node:fs" as string)) as NodeFs;
  const { URL, process } = globalThis as unknown as {
    URL: new (input: string, base: string) => object;
    process: { env: Readonly<Record<string, string | undefined>> };
  };
  const url = new URL("../../../../crates/goat2-client-core/" + pathInCore, (import.meta as unknown as { url: string }).url);
  return {
    value: JSON.parse(fs.readFileSync(url, "utf8")) as T,
    update: process.env.GOAT2_UPDATE_GOLDEN === "1",
    write: (value) => fs.writeFileSync(url, formatGolden(value)),
  };
}

export interface GoldenAnswer {
  readonly section: string;
  readonly name: string;
  readonly actual: Json;
  readonly expected: Json;
}

/**
 * Replays every case of a sectioned fixture through `rules`, one rule per section. A section without a rule, or a rule
 * without a section, throws. With GOAT2_UPDATE_GOLDEN=1 the answers are written to the fixture and not compared.
 */
export async function replaySharedGolden(pathInCore: string, rules: Readonly<Record<string, (input: never) => unknown>>): Promise<readonly GoldenAnswer[]> {
  const golden = await openSharedGolden<GoldenSections>(pathInCore);
  const listed = Object.keys(golden.value.sections).sort().join();
  const known = Object.keys(rules).sort().join();
  if (listed !== known) throw new Error(pathInCore + ": the fixture has sections " + listed + ", the test has rules for " + known);
  const answers: GoldenAnswer[] = [];
  const sections: Record<string, readonly GoldenCase[]> = {};
  for (const [section, cases] of Object.entries(golden.value.sections)) {
    if (cases.length === 0) throw new Error(pathInCore + ": section " + section + " has no cases");
    sections[section] = cases.map((c) => {
      const actual = JSON.parse(JSON.stringify(rules[section]?.(c.input as never) ?? null)) as Json;
      if (golden.update && c.rustExpect !== undefined && c.expect !== null && JSON.stringify(actual) !== JSON.stringify(c.expect)) {
        throw new Error(pathInCore + ": " + section + " / " + c.name + " records a difference and its TypeScript answer changed: edit the case by hand");
      }
      answers.push({ section, name: c.name, actual, expected: golden.update ? actual : c.expect });
      return { ...c, expect: actual };
    });
  }
  if (golden.update) golden.write({ ...golden.value, sections });
  return answers;
}

/** Two-space JSON with every case (an object that has a "name") on one line, so a changed case is one changed line. */
export function formatGolden(value: unknown): string {
  const render = (node: unknown, indent: string): string => {
    if (typeof node !== "object" || node === null) return JSON.stringify(node);
    if (!Array.isArray(node) && "name" in node) return JSON.stringify(node);
    const entries: readonly (readonly [string, unknown])[] = Array.isArray(node)
      ? node.map((item) => ["", item] as const)
      : Object.entries(node).map(([key, item]) => [JSON.stringify(key) + ": ", item] as const);
    const [open, close] = Array.isArray(node) ? ["[", "]"] : ["{", "}"];
    if (entries.length === 0) return open + close;
    const inner = indent + "  ";
    return open + "\n" + entries.map(([key, item]) => inner + key + render(item, inner)).join(",\n") + "\n" + indent + close;
  };
  return render(value, "") + "\n";
}
