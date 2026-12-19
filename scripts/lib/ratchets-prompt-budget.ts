// prompt-budget ratchet (R1-L2): the resident prompt text and tool listing GOAT sends every agent session,
// measured straight from checked-in sources so fast CI (pnpm check:ratchets) catches growth without running Rust:
//   - every string literal in the production part of crates/goat2-host-core/src/core/instructions.rs
//     and the files split out of it, instructions_catalog.rs and instructions_framing.rs
//     (the composed GOAT rules: discipline, orchestration, pull requests, runtime info),
//   - the resident skill cores from crates/goat2-host-skills/src/skills/builtin.rs (PROMPT_SKILL_ITEMS),
//   - the MCP tools GOAT lists to every engine (registry.json entries with a listing): name, description and
//     input schema; goat_screen_run / goat_run take theirs from goat2-contracts at load time in a compact listed
//     form (goat2-host-mcp-catalog listed_contract_schema), measured here from the checked-in
//     packages/contracts-rs/schema files through listedContractSchema (instructions_budget_tests.rs asserts the
//     Rust side equals the catalog, ratchets.test.ts asserts this side hashes to prompt_budget.json), and
//   - the CORE_SIGNATURE_PATHS list that builds goat_call's "Common paths" (crates/goat2-host-mcp/src/mcp/listing.rs;
//     the rendered text is capped there at 1,500 UTF-16 units before it falls back to compact signatures).
// The Rust test crates/goat2-host-core/src/core/instructions_budget_tests.rs also pins the exact composed prompt
// bytes per profile (prompt_budget.json).
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import type { RatchetFinding } from "./ratchets.ts";

export const PROMPT_INSTRUCTIONS_FILE = "crates/goat2-host-core/src/core/instructions.rs";
/**
 * instructions.rs and the files split out of it (Wave M1): their production parts are measured
 * together, so moving text between them never changes the count.
 */
export const PROMPT_INSTRUCTIONS_FILES = [
  PROMPT_INSTRUCTIONS_FILE,
  "crates/goat2-host-ports/src/core/instructions.rs",
  "crates/goat2-host-core/src/core/instructions_catalog.rs",
  "crates/goat2-host-core/src/core/instructions_framing.rs",
  "crates/goat2-host-ports/src/core/instructions_framing.rs",
] as const;
export const PROMPT_REGISTRY_FILE = "crates/goat2-host-mcp-catalog/src/registry.json";
export const PROMPT_SKILLS_FILE = "crates/goat2-host-skills/src/skills/builtin.rs";
export const PROMPT_MCP_FILE = "crates/goat2-host-mcp/src/mcp/listing.rs";
/** Resident skill cores compose_session_instructions adds (code mode, browser, computer use, screen code, phone use). */
export const PROMPT_SKILL_ITEMS = [
  "SCREEN_CODE_SKILL_CORE",
  "PHONE_USE_SKILL_CORE",
  "CODE_MODE_SKILL_CORE",
  "browser_skill_core",
  "computer_use_skill_core",
] as const;
/** Listed tools whose input schema goat2-contracts generates: catalog path -> checked-in schema file. */
export const PROMPT_CONTRACT_SCHEMAS: Readonly<Record<string, string>> = {
  "screen.run": "packages/contracts-rs/schema/ScreenRunRequest.schema.json",
  "code.run": "packages/contracts-rs/schema/CodeRunRequest.schema.json",
};

/**
 * The prompt part of instructions.rs: everything before its first `#[cfg(test)]` line, minus the
 * `MCP_CATALOG_GROUPS` path index (never sent to agents; every new MCP tool adds a line there).
 */
export function productionPart(text: string): string {
  const match = /^#\[cfg\(test\)\]/mu.exec(text);
  const production = match === null ? text : text.slice(0, match.index);
  return production.replace(/^(?:pub\(super\) )?const MCP_CATALOG_GROUPS\b[\s\S]*?^\];\n/mu, "");
}

/**
 * The listed form of a generated contract schema, as goat2-host-mcp-catalog's
 * `listed_contract_schema`: `$defs` inlined into each `$ref` (definition keys never override the
 * referencing object's), `$schema` and the root `title` dropped, every string `format` keyword dropped.
 */
export function listedContractSchema(schema: unknown): unknown {
  const copy = JSON.parse(JSON.stringify(schema)) as unknown;
  if (copy === null || typeof copy !== "object" || Array.isArray(copy)) return copy;
  const root = copy as Record<string, unknown>;
  const defs = (root.$defs ?? {}) as Record<string, Record<string, unknown>>;
  delete root.$defs;
  delete root.$schema;
  const walk = (value: unknown): void => {
    if (Array.isArray(value)) {
      value.forEach(walk);
      return;
    }
    if (value === null || typeof value !== "object") return;
    const object = value as Record<string, unknown>;
    const ref = object.$ref;
    if (typeof ref === "string" && ref.startsWith("#/$defs/")) {
      delete object.$ref;
      const def = defs[ref.slice("#/$defs/".length)];
      if (def !== undefined) {
        for (const [key, item] of Object.entries(def)) {
          if (!(key in object)) object[key] = JSON.parse(JSON.stringify(item)) as unknown;
        }
      }
    }
    if (typeof object.format === "string") delete object.format;
    Object.values(object).forEach(walk);
  };
  walk(root);
  delete root.title;
  return root;
}

/** JSON with object keys sorted at every level and no whitespace (serde_json's BTreeMap order). */
export function canonicalJson(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (value !== null && typeof value === "object") {
    const entries = Object.entries(value as Record<string, unknown>).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
    return `{${entries.map(([k, v]) => `${JSON.stringify(k)}:${canonicalJson(v)}`).join(",")}}`;
  }
  return JSON.stringify(value);
}

/** One top-level `(pub )?const NAME` (to its closing `";` or `];`) or `pub fn NAME` (to its closing `}` line). */
export function rustItem(text: string, name: string, file = PROMPT_SKILLS_FILE): string {
  const start = new RegExp(`^(?:pub(?:\\([a-z]+\\))? )?(const|fn) ${name}\\b`, "mu").exec(text);
  if (start === null) throw new Error(`prompt-budget: ${name} not found in ${file}`);
  const rest = text.slice(start.index);
  const end = start[1] === "const" ? /(?:";|^\];)\n/mu.exec(rest) : /^\}\n/mu.exec(rest);
  if (end === null) throw new Error(`prompt-budget: ${name} has no end in ${file}`);
  return rest.slice(0, end.index + end[0].length);
}

/**
 * UTF-8 bytes inside every string literal ("...", r"...", r#"..."#, b"...") of Rust source, as
 * written (escapes count as typed). Comments, char literals and lifetimes are skipped.
 */
export function rustStringLiteralBytes(source: string): number {
  let total = 0;
  let i = 0;
  const n = source.length;
  const bytes = (s: string) => Buffer.byteLength(s, "utf8");
  while (i < n) {
    const c = source[i];
    const next = source[i + 1];
    if (c === "/" && next === "/") {
      const end = source.indexOf("\n", i);
      i = end === -1 ? n : end + 1;
      continue;
    }
    if (c === "/" && next === "*") {
      let depth = 1;
      i += 2;
      while (i < n && depth > 0) {
        if (source[i] === "/" && source[i + 1] === "*") {
          depth++;
          i += 2;
        } else if (source[i] === "*" && source[i + 1] === "/") {
          depth--;
          i += 2;
        } else {
          i++;
        }
      }
      continue;
    }
    if (c === "'") {
      if (next === "\\") {
        const end = source.indexOf("'", i + 3);
        i = end === -1 ? n : end + 1;
      } else if (source[i + 2] === "'") {
        i += 3;
      } else {
        i++; // a lifetime
      }
      continue;
    }
    const prevIdent = i > 0 && /[A-Za-z0-9_]/u.test(source[i - 1] ?? "");
    const raw = /^b?r(#*)"/u.exec(source.slice(i, i + 260));
    if (raw !== null && !prevIdent) {
      const hashes = raw[1] ?? "";
      const start = i + raw[0].length;
      const end = source.indexOf(`"${hashes}`, start);
      const stop = end === -1 ? n : end;
      total += bytes(source.slice(start, stop));
      i = stop + 1 + hashes.length;
      continue;
    }
    if (c === '"' || (c === "b" && next === '"' && !prevIdent)) {
      let j = c === "b" ? i + 2 : i + 1;
      const start = j;
      while (j < n && source[j] !== '"') {
        j += source[j] === "\\" ? 2 : 1;
      }
      total += bytes(source.slice(start, j));
      i = j + 1;
      continue;
    }
    i++;
  }
  return total;
}

interface ListedEntry {
  readonly path?: unknown;
  readonly name?: unknown;
  readonly listing?: unknown;
  readonly description?: unknown;
  readonly inputSchema?: unknown;
}

export interface PromptBudgetSources {
  readonly instructions: string;
  readonly registry: string;
  readonly skills: string;
  readonly mcp: string;
  /** Checked-in contract schema text by file (PROMPT_CONTRACT_SCHEMAS values). */
  readonly contractSchemas: Readonly<Record<string, string>>;
}

/** One finding per resident prompt source, weighted by its bytes. */
export function promptBudgetFindings(sources: PromptBudgetSources): RatchetFinding[] {
  const finding = (file: string, detail: string, weight: number): RatchetFinding => ({
    ratchet: "prompt-budget",
    file,
    line: 1,
    detail: `${detail}: ${weight} B`,
    weight,
  });
  const findings: RatchetFinding[] = [
    finding(PROMPT_INSTRUCTIONS_FILE, "prompt string literals", rustStringLiteralBytes(productionPart(sources.instructions))),
  ];
  for (const name of PROMPT_SKILL_ITEMS) {
    findings.push(finding(PROMPT_SKILLS_FILE, name, rustStringLiteralBytes(rustItem(sources.skills, name))));
  }
  const signaturePaths = rustItem(sources.mcp, "CORE_SIGNATURE_PATHS", PROMPT_MCP_FILE);
  findings.push(finding(PROMPT_MCP_FILE, "CORE_SIGNATURE_PATHS (goat_call Common paths)", rustStringLiteralBytes(signaturePaths)));
  const entries = JSON.parse(sources.registry) as readonly ListedEntry[];
  for (const entry of entries) {
    if (typeof entry.listing !== "string") continue;
    const schemaFile = PROMPT_CONTRACT_SCHEMAS[String(entry.path)];
    let inputSchema = entry.inputSchema;
    if (schemaFile !== undefined) {
      const text = sources.contractSchemas[schemaFile];
      if (text === undefined) throw new Error(`prompt-budget: missing ${schemaFile}`);
      inputSchema = listedContractSchema(JSON.parse(text) as unknown);
    } else if (inputSchema === undefined) {
      throw new Error(`prompt-budget: listed tool ${String(entry.path)} has no input schema; add its source to PROMPT_CONTRACT_SCHEMAS`);
    }
    const tool = JSON.stringify({ name: entry.name, description: entry.description, inputSchema });
    findings.push(finding(PROMPT_REGISTRY_FILE, `${String(entry.name)} (${entry.listing}) listed`, Buffer.byteLength(tool, "utf8")));
  }
  return findings;
}

export function measurePromptBudget(repoRoot: string): RatchetFinding[] {
  const read = (file: string) => NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
  const contractSchemas: Record<string, string> = {};
  for (const file of Object.values(PROMPT_CONTRACT_SCHEMAS)) contractSchemas[file] = read(file);
  return promptBudgetFindings({
    instructions: PROMPT_INSTRUCTIONS_FILES.map((file) => productionPart(read(file))).join("\n"),
    registry: read(PROMPT_REGISTRY_FILE),
    skills: read(PROMPT_SKILLS_FILE),
    mcp: read(PROMPT_MCP_FILE),
    contractSchemas,
  });
}
