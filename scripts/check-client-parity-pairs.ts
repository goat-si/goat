#!/usr/bin/env node
// Holds the logic that the TypeScript client (packages/goat2-client, packages/bot-face) and the Rust client crates
// (crates/goat2-client-core, crates/goat2-client-markdown, crates/goat2-bot-face) both implement together.
// Manifest: scripts/client-parity-pairs.json. Node built-ins only.
//
//   pnpm check:parity                           runs this after the surface parity gates (scripts/check-surface-parity.ts)
//   node scripts/check-client-parity-pairs.ts   this check alone
//
// Every pair: (a) both files exist; (b) each file starts with one "// Parity-Pair: <counterpart>" line per counterpart, and
// no file carries a marker the manifest does not list; (c) the golden fixture exists and is read by a Rust test and by a
// TypeScript test of these packages, none of them skipped, and a pair without a fixture says why. A pair on a sectioned
// fixture names its sections, and no section is unclaimed. The tests themselves compare the answers.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export interface ClientParityPair {
  readonly tsPath: string;
  readonly rustPath: string;
  readonly goldenFixture: string | null;
  /** The sections of a sectioned fixture that this pair answers. */
  readonly goldenSections?: readonly string[];
  readonly intentionalDiffs?: readonly string[];
  readonly reason?: string;
}

export interface ClientParityManifest {
  readonly description: string;
  readonly pairs: readonly ClientParityPair[];
  /** Rust files whose TypeScript counterpart is outside the client packages; listed for readers, not marked. */
  readonly counterpartElsewhere: readonly { readonly rustPath: string; readonly counterpart: string; readonly reason: string }[];
}

export interface PairFinding {
  readonly where: string;
  readonly message: string;
}

export interface RepoFiles {
  /** Every TypeScript and Rust file of the client packages. */
  readonly files: readonly string[];
  readonly read: (path: string) => string | undefined;
}

export const MANIFEST = "scripts/client-parity-pairs.json";
export const CLIENT_ROOTS = ["packages/goat2-client", "packages/bot-face", "crates/goat2-client-core", "crates/goat2-client-markdown", "crates/goat2-bot-face"] as const;
const MARKER = "// Parity-Pair: ";
const TS_FILE = /^packages\/(?:goat2-client\/(?:src|runtime)|bot-face\/src\/engine)\/.+\.ts$/;
const RUST_FILE = /^crates\/goat2-(?:client-core|client-markdown|bot-face)\/src\/.+\.rs$/;
const TS_TEST = /\.test\.ts$/;
const RUST_TEST = /\/tests?(?:\/|[._])|_tests?\.rs$/;

/** The counterparts named in the marker lines a file starts with. */
export function headerMarkers(text: string): string[] {
  const markers: string[] = [];
  for (const line of text.split("\n")) {
    if (!line.startsWith(MARKER)) break;
    markers.push(line.slice(MARKER.length).trim());
  }
  return markers;
}

const codeLines = (text: string): string => text.split("\n").filter((line) => !/^\s*(?:\/\/|\*|\/\*)/.test(line)).join("\n");

/** Why a test file does not count as a replay: it holds no test, or a skipped, ignored or focused one. */
export function idleTest(file: string, text: string): string | undefined {
  const code = codeLines(text);
  if (file.endsWith(".rs")) {
    if (/#\[ignore\b/.test(code)) return "has an ignored test";
    return /#\[test\]/.test(code) ? undefined : "has no #[test]";
  }
  if (/\b(?:it|test|describe)\s*\.\s*(?:\w+\s*\.\s*)*(?:skip|skipIf|runIf|only|todo|fails)\b|\bx(?:it|test|describe)\b/.test(code)) return "has a skipped or focused test";
  return /\b(?:it|test)\s*(?:\.each)?\s*\(/.test(code) ? undefined : "has no test";
}

/** Whether code (comment lines left out) names the file in a string: "fixtures/a.json" and "../../x/fixtures/a.json" do. */
export function readsFixture(text: string, fixture: string): boolean {
  const code = codeLines(text);
  const name = fixture.slice(fixture.lastIndexOf("/") + 1);
  for (const match of code.matchAll(/(["'\x60])([^"'\x60\n]*\.json)\1/g)) {
    const path = (match[2] ?? "").replace(/^(?:\.\.?\/)+/, "");
    if (path === name || (path.endsWith("/" + name) && fixture.endsWith(path))) return true;
  }
  return false;
}

export function checkClientParityPairs(manifest: ClientParityManifest, repo: RepoFiles): PairFinding[] {
  const findings: PairFinding[] = [];
  const add = (where: string, message: string) => findings.push({ where, message });
  const expected = new Map<string, Set<string>>();
  const expect = (file: string, counterpart: string) => {
    const held = expected.get(file) ?? new Set<string>();
    held.add(counterpart);
    expected.set(file, held);
  };
  const claimed = new Map<string, Set<string>>();
  const seen = new Set<string>();

  if (manifest.pairs.length === 0) add(MANIFEST, "lists no pairs");
  for (const pair of manifest.pairs) {
    const id = pair.tsPath + " <-> " + pair.rustPath;
    if (seen.has(id)) add(MANIFEST, id + " is listed twice");
    seen.add(id);
    if (!TS_FILE.test(pair.tsPath) || TS_TEST.test(pair.tsPath)) add(MANIFEST, pair.tsPath + " is not a source file of packages/goat2-client or the bot face engine");
    if (!RUST_FILE.test(pair.rustPath)) add(MANIFEST, pair.rustPath + " is not a source file of the Rust client crates");
    for (const file of [pair.tsPath, pair.rustPath]) {
      if (repo.read(file) === undefined) add(MANIFEST, file + " does not exist: point the pair at the moved file, or drop the pair with its counterpart's marker");
    }
    expect(pair.tsPath, pair.rustPath);
    expect(pair.rustPath, pair.tsPath);
    if ([...(pair.intentionalDiffs ?? []), pair.reason ?? "-"].some((note) => note.trim().length === 0)) add(MANIFEST, id + " has a blank note");

    if (pair.goldenFixture === null) {
      if ((pair.reason ?? "").trim().length === 0) add(MANIFEST, id + " has no goldenFixture and no reason");
      if (pair.goldenSections !== undefined) add(MANIFEST, id + " names goldenSections without a goldenFixture");
      continue;
    }
    const sections = claimed.get(pair.goldenFixture) ?? new Set<string>();
    for (const section of pair.goldenSections ?? []) sections.add(section);
    claimed.set(pair.goldenFixture, sections);
  }

  for (const [file, counterparts] of expected) {
    const text = repo.read(file);
    if (text === undefined) continue;
    const held = headerMarkers(text);
    for (const counterpart of counterparts) {
      if (!held.includes(counterpart)) add(file, 'must start with "' + MARKER + counterpart + '"');
    }
    if (new Set(held).size !== held.length) add(file, "names a counterpart twice");
  }
  for (const file of repo.files) {
    const text = repo.read(file) ?? "";
    if (!text.includes(MARKER)) continue;
    const markers = text.split("\n").filter((line) => line.trimStart().startsWith(MARKER)).map((line) => line.trimStart().slice(MARKER.length).trim());
    for (const counterpart of markers) {
      if (!expected.get(file)?.has(counterpart)) add(file, "marks " + counterpart + ", but " + MANIFEST + " does not list that pair");
    }
    if (markers.length > headerMarkers(text).length) add(file, "has a Parity-Pair marker below the top of the file");
  }

  const rustTests = repo.files.filter((file) => file.endsWith(".rs") && RUST_TEST.test(file));
  const tsTests = repo.files.filter((file) => TS_TEST.test(file));
  for (const [fixture, sections] of claimed) {
    const text = repo.read(fixture);
    if (text === undefined) {
      add(MANIFEST, "goldenFixture " + fixture + " does not exist");
      continue;
    }
    const readers = (tests: readonly string[]) => tests.filter((file) => readsFixture(repo.read(file) ?? "", fixture));
    const sides = [
      { tests: readers(rustTests), missing: "is read by no Rust test of goat2-client-core, goat2-client-markdown or goat2-bot-face" },
      { tests: readers(tsTests), missing: "is read by no TypeScript test of packages/goat2-client or packages/bot-face" },
    ];
    for (const { tests, missing } of sides) {
      if (tests.length === 0) add(fixture, missing);
      for (const file of tests) {
        const idle = idleTest(file, repo.read(file) ?? "");
        if (idle !== undefined) add(file, "reads " + fixture + " but " + idle);
      }
    }
    let present: Readonly<Record<string, unknown>> | undefined;
    try {
      present = (JSON.parse(text) as { readonly sections?: Readonly<Record<string, unknown>> }).sections;
    } catch (error) {
      add(fixture, "is not JSON: " + (error instanceof Error ? error.message : String(error)));
      continue;
    }
    for (const section of sections) {
      const cases = present?.[section];
      if (!Array.isArray(cases) || cases.length === 0) add(MANIFEST, fixture + " has no cases for section " + section);
      for (const { tests } of sides) {
        if (tests.length > 0 && !tests.some((file) => new RegExp("\\b" + section + "\\b").test(codeLines(repo.read(file) ?? "")))) {
          add(tests[0] ?? fixture, "does not name section " + section + " of " + fixture);
        }
      }
    }
    if (present === undefined) continue;
    if (Object.keys(present).length === 0) add(fixture, "has no sections");
    for (const pair of manifest.pairs) {
      if (pair.goldenFixture === fixture && (pair.goldenSections ?? []).length === 0) add(MANIFEST, pair.tsPath + " <-> " + pair.rustPath + " must name its goldenSections of " + fixture);
    }
    for (const section of Object.keys(present)) if (!sections.has(section)) add(fixture, "section " + section + " belongs to no pair in " + MANIFEST);
  }

  for (const other of manifest.counterpartElsewhere) {
    if (repo.read(other.rustPath) === undefined) add(MANIFEST, "counterpartElsewhere: " + other.rustPath + " does not exist");
    if (other.counterpart.trim().length === 0 || other.reason.trim().length === 0) add(MANIFEST, "counterpartElsewhere: " + other.rustPath + " needs a counterpart and a reason");
  }
  return findings;
}

/** Reads the manifest and the client packages of a checkout. */
export function runClientParityPairs(root: string): { readonly findings: PairFinding[]; readonly summary: string } {
  const listed = execFileSync("git", ["-c", "core.quotepath=false", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", ...CLIENT_ROOTS], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  const cache = new Map<string, string | undefined>();
  const read = (path: string): string | undefined => {
    if (!cache.has(path)) cache.set(path, existsSync(join(root, path)) ? readFileSync(join(root, path), "utf8") : undefined);
    return cache.get(path);
  };
  const manifest = JSON.parse(readFileSync(join(root, MANIFEST), "utf8")) as ClientParityManifest;
  const files = listed.split("\0").filter((file) => /\.(?:ts|rs)$/.test(file));
  const findings = checkClientParityPairs(manifest, { files, read });
  const covered = manifest.pairs.filter((pair) => pair.goldenFixture !== null).length;
  return { findings, summary: manifest.pairs.length + " pairs, " + covered + " with shared golden vectors" };
}

/** Prints the findings; true when there are none. */
export function reportClientParityPairs(root: string): boolean {
  const { findings, summary } = runClientParityPairs(root);
  for (const finding of findings) console.error(finding.where + ": [client-pairs] " + finding.message);
  console.log("client parity pairs: " + summary + "; " + findings.length + " finding(s)");
  return findings.length === 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (!reportClientParityPairs(resolve(fileURLToPath(new URL(".", import.meta.url)), ".."))) process.exitCode = 1;
}
