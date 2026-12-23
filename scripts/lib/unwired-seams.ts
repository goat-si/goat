// Static audit of four wiring seams where GOAT 2 has built a capability but left a layer unwired (Track 0, T0-1).
// Pure text parsing: no cargo, no tsc, no module resolution, so it runs in well under 3 s on the whole repository.
//
//   A phone-command-wiring           PhoneCommand variants vs. the phone adapter/engine, the screen-run phone port and
//                                    the screen.phone() prelude
//   B builtin-skill-core-wiring      *_SKILL_CORE / *_skill_core* skills vs. the skill registry, skill.set_enabled and
//                                    the session instructions
//   C device-action-and-frame-parity DeviceActionInput, ClientFrame and HostFrame variants vs. production Rust and
//                                    shipped TypeScript
//   D ts-orphan-exports-and-stubs    exported TS declarations nothing else uses, and "not implemented" throws
//
// An item is a (variant, layer) pair with no reference in that layer, keyed without line numbers so the baseline in
// scripts/unwired-seams-baseline.json stays stable. Limits are deliberate and lenient (a match can be a coincidence,
// never a flake): a common tag string such as "error" satisfies the TS layer wherever it appears, and code that names a
// variant through Self:: or a glob import is not seen.
import { isBudgetedFile, isProductionRust, isTestCode, rustProductionMask as maskRustSource } from "./ratchet-source.ts";

// One audit masks the same large Rust files several times (builtin.rs, the frame parts); auditUnwiredSeams clears this.
const maskCache = new Map<string, string>();
function rustProductionMask(text: string, keepStrings = false): string {
  const key = (keepStrings ? "s" : "c") + text;
  let masked = maskCache.get(key);
  if (masked === undefined) maskCache.set(key, (masked = maskRustSource(text, keepStrings)));
  return masked;
}

export const SEAM_IDS = [
  "phone-command-wiring",
  "builtin-skill-core-wiring",
  "device-action-and-frame-parity",
  "ts-orphan-exports-and-stubs",
] as const;
export type SeamId = (typeof SEAM_IDS)[number];

export const SEAM_DESCRIPTIONS: Record<SeamId, string> = {
  "phone-command-wiring":
    "PhoneCommand variants (goat2-phone protocol.rs) missing from the phone adapter/engine, the screen-run phone port or the screen.phone() prelude",
  "builtin-skill-core-wiring":
    "Built-in skill cores (goat2-host-skills *_SKILL_CORE) missing from the skill registry, skill.set_enabled or the session instructions",
  "device-action-and-frame-parity":
    "DeviceActionInput, ClientFrame and HostFrame variants with no production Rust use or no shipped TypeScript use",
  "ts-orphan-exports-and-stubs":
    "Exported TS declarations no other production file uses (and unused in their own file), and 'not implemented' throws",
};

export interface SeamResult {
  readonly id: SeamId;
  readonly items: readonly string[];
}

/** Repository view the audit reads: tracked file paths and a reader that returns undefined for a missing file. */
export interface SeamRepo {
  readonly files: readonly string[];
  read(file: string): string | undefined;
}

export const PHONE_PROTOCOL = "crates/goat2-phone/src/protocol.rs";
export const PHONE_ADAPTER_FILES = ["crates/goat2-phone/src/adapter.rs", "crates/goat2-phone/src/engine.rs"];
/** Submodules of the adapter and engine: their production files dispatch PhoneCommand variants too. */
export const PHONE_ADAPTER_DIRS = ["crates/goat2-phone/src/adapter/", "crates/goat2-phone/src/engine/"];
export const PHONE_PORT = "crates/goat2-host-screen/src/screen/phone_port.rs";
export const SCREEN_PRELUDE = "crates/goat2-screen-cell/src/prelude.js";
/** Screen-run method names that differ from the snake_case of PhoneCommand::method_name (reviewed renames). */
export const PHONE_METHOD_ALIASES: Readonly<Record<string, string>> = {
  "phone.fill": "phone_type",
  "phone.button": "phone_press",
};
export const SKILLS_DIR = "crates/goat2-host-skills/src/skills/";
export const SKILL_BUILTIN = "crates/goat2-host-skills/src/skills/builtin.rs";
export const SKILL_SET_ENABLED = "crates/goat2-host-ports/src/mcp/control_extended.rs";
export const SESSION_INSTRUCTIONS = "crates/goat2-host-core/src/core/instructions.rs";
export const DEVICE_TYPES = "crates/goat2-host-device/src/device/types.rs";
export const SUBSCRIBE_DIR = "crates/goat2-contracts/src/subscribe/";
export const SUBSCRIBE_FILE = "crates/goat2-contracts/src/subscribe.rs";

const lineOf = (text: string, index: number): number => (text.slice(0, index).match(/\n/gu)?.length ?? 0) + 1;

function must(repo: SeamRepo, file: string): string {
  const text = repo.read(file);
  if (text === undefined) throw new Error("audit-unwired-seams: " + file + " is missing; update scripts/lib/unwired-seams.ts");
  return text;
}

export function snakeCase(name: string): string {
  return name.replace(/([a-z0-9])([A-Z])/gu, "$1_$2").replace(/([A-Z]+)([A-Z][a-z])/gu, "$1_$2").toLowerCase();
}
export function camelCase(name: string): string {
  return name.charAt(0).toLowerCase() + name.slice(1);
}

/** Index just past the bracket that closes the one at "open" (code must be comment/string masked). */
function closeOf(code: string, open: number): number {
  const pairs: Record<string, string> = { "{": "}", "(": ")", "[": "]" };
  const want = [pairs[code[open] ?? ""]];
  if (want[0] === undefined) throw new Error("closeOf: no bracket at " + open);
  for (let i = open + 1; i < code.length; i++) {
    const c = code[i] ?? "";
    if (pairs[c] !== undefined) want.push(pairs[c]);
    else if (c === want[want.length - 1]) {
      want.pop();
      if (want.length === 0) return i + 1;
    }
  }
  throw new Error("closeOf: unbalanced bracket at line " + lineOf(code, open));
}

export interface ParsedVariant {
  readonly name: string;
  /** Raw attribute text above the variant (comments removed, strings kept). */
  readonly attrs: string;
}

/**
 * Variants listed from "start" until the unmatched closing brace: optional #[..] attributes, a name, an optional
 * {..} or (..) payload, then a comma. "code" has comments and strings blanked; "withStrings" keeps strings.
 */
export function parseVariantList(code: string, withStrings: string, start: number): ParsedVariant[] {
  const variants: ParsedVariant[] = [];
  let i = start;
  const skipSpace = () => { while (i < code.length && /\s/u.test(code[i] ?? "")) i++; };
  for (;;) {
    skipSpace();
    const attrStart = i;
    while (code[i] === "#") {
      i++;
      skipSpace();
      if (code[i] !== "[") throw new Error("parseVariantList: bad attribute at line " + lineOf(code, i));
      i = closeOf(code, i);
      skipSpace();
    }
    const attrs = withStrings.slice(attrStart, i);
    if (i >= code.length || code[i] === "}") return variants;
    const name = /^[A-Za-z_]\w*/u.exec(code.slice(i, i + 200))?.[0];
    if (name === undefined) throw new Error("parseVariantList: expected a variant at line " + lineOf(code, i));
    variants.push({ name, attrs });
    i += name.length;
    skipSpace();
    if (code[i] === "{" || code[i] === "(") { i = closeOf(code, i); skipSpace(); }
    if (code[i] === "=") { while (i < code.length && code[i] !== "," && code[i] !== "}") i++; }
    if (code[i] === ",") i++;
  }
}

/** Variants of "pub enum <name> { .. }" in a Rust file. */
export function rustEnumVariants(text: string, enumName: string): ParsedVariant[] {
  const code = rustProductionMask(text);
  const withStrings = rustProductionMask(text, true);
  const m = new RegExp("\\benum\\s+" + enumName + "\\b[^{;]*\\{", "u").exec(code);
  if (!m) return [];
  return parseVariantList(code, withStrings, (m.index ?? 0) + m[0].length);
}

/** Variants a macro_rules! part appends after its "$($variants)*" pass-through (ClientFrame/HostFrame parts). */
export function macroPartVariants(text: string): ParsedVariant[] {
  const code = rustProductionMask(text);
  const withStrings = rustProductionMask(text, true);
  const at = code.indexOf("$($variants)*");
  if (at < 0 || !/\bmacro_rules!/u.test(code)) return [];
  return parseVariantList(code, withStrings, at + "$($variants)*".length);
}

/** The wire tag of a variant: an explicit #[serde(rename = "..")] wins, else the enum's rename_all casing. */
export function variantTag(variant: ParsedVariant, casing: "snake" | "camel"): string {
  const renamed = /\brename\s*=\s*"([^"]+)"/u.exec(variant.attrs)?.[1];
  if (renamed !== undefined) return renamed;
  return casing === "snake" ? snakeCase(variant.name) : camelCase(variant.name);
}

/** Blank "use ..;" declarations so an import is never counted as a use. */
export function blankUseDeclarations(code: string): string {
  return code.replace(/(^|[;{}])(\s*(?:pub(?:\s*\([^)]*\))?\s+)?use\s[^;]*;)/gu, (_all, lead: string, decl: string) => lead + decl.replace(/[^\n]/gu, " "));
}

// ---------- Seam A ----------

export function auditPhoneCommandWiring(repo: SeamRepo): string[] {
  const protocol = must(repo, PHONE_PROTOCOL);
  const variants = rustEnumVariants(protocol, "PhoneCommand");
  if (variants.length === 0) throw new Error("audit-unwired-seams: no PhoneCommand enum in " + PHONE_PROTOCOL);
  const withStrings = rustProductionMask(protocol, true);
  const methodNames = new Map<string, string>();
  const fnAt = /\bfn\s+method_name\b/u.exec(withStrings);
  if (fnAt) {
    const open = withStrings.indexOf("{", fnAt.index);
    const body = withStrings.slice(open, closeOf(rustProductionMask(protocol), open));
    for (const m of body.matchAll(/\bSelf::(\w+)[^=]*=>\s*"([^"]+)"/gu)) methodNames.set(m[1] ?? "", m[2] ?? "");
  }
  const adapterSubmodules = repo.files
    .filter((file) => PHONE_ADAPTER_DIRS.some((dir) => file.startsWith(dir)) && file.endsWith(".rs") && isProductionRust(file))
    .sort();
  const adapterCode = [...PHONE_ADAPTER_FILES, ...adapterSubmodules].map((file) => rustProductionMask(must(repo, file))).join("\n");
  const portMethods = new Set([...rustProductionMask(must(repo, PHONE_PORT), true).matchAll(/"(phone_\w+)"/gu)].map((m) => m[1]));
  const preludeMethods = new Set([...must(repo, SCREEN_PRELUDE).matchAll(/\bphoneCall\(\s*['"](phone_\w+)['"]/gu)].map((m) => m[1]));
  const items: string[] = [];
  for (const { name } of variants) {
    const method = methodNames.get(name) ?? "phone." + camelCase(name);
    const screenMethod = PHONE_METHOD_ALIASES[method] ?? "phone_" + snakeCase(method.replace(/^phone\./u, ""));
    if (!new RegExp("\\bPhoneCommand::" + name + "\\b", "u").test(adapterCode)) items.push("adapter:" + name);
    if (!portMethods.has(screenMethod)) items.push("screen_run:" + name + " (" + screenMethod + ")");
    if (!preludeMethods.has(screenMethod)) items.push("prelude:" + name + " (" + screenMethod + ")");
  }
  return items;
}

// ---------- Seam B ----------

function rustFnBody(text: string, fnName: string): string | undefined {
  const code = rustProductionMask(text);
  const m = new RegExp("\\bfn\\s+" + fnName + "\\b", "u").exec(code);
  if (!m) return undefined;
  const open = code.indexOf("{", m.index);
  return rustProductionMask(text, true).slice(open, closeOf(code, open));
}

function rustItemText(text: string, itemName: string): string | undefined {
  const code = rustProductionMask(text);
  const m = new RegExp("\\b(?:const|static)\\s+" + itemName + "\\b", "u").exec(code);
  if (!m) return undefined;
  const end = code.indexOf(";", m.index);
  return rustProductionMask(text, true).slice(m.index, end < 0 ? code.length : end);
}

const KEBAB_LITERAL = /"([a-z][a-z0-9]*(?:-[a-z0-9]+)*)"/gu;
const kebabLiterals = (body: string): string[] => [...body.matchAll(KEBAB_LITERAL)].map((m) => m[1] ?? "");

/** The slugs of the built-in skill registry const (`slug: "<kebab>"` entries), when a body names it. */
const REGISTRY_CONST = "BUILT_IN_SKILL_REGISTRY";
function registrySlugs(builtin: string): string[] {
  const registry = rustItemText(builtin, REGISTRY_CONST);
  if (registry === undefined) return [];
  return [...registry.matchAll(/\bslug\s*:\s*"([a-z][a-z0-9]*(?:-[a-z0-9]+)*)"/gu)].map((m) => m[1] ?? "");
}

/**
 * Skill slugs a function accepts: its own kebab literals, the registry const's slugs when it reads the registry, plus
 * those of the registry functions it calls.
 */
function acceptedSlugs(body: string | undefined, builtin: string, seen = new Set<string>()): Set<string> {
  const out = new Set<string>(body === undefined ? [] : kebabLiterals(body));
  if (body === undefined) return out;
  if (new RegExp("\\b" + REGISTRY_CONST + "\\b", "u").test(body)) for (const slug of registrySlugs(builtin)) out.add(slug);
  for (const callee of [
    "parse_built_in_skill",
    "is_registered_built_in_skill_name",
    "canonical_built_in_skill_name",
    "built_in_skill_entry",
  ]) {
    if (seen.has(callee) || !new RegExp("\\b" + callee + "\\s*\\(", "u").test(body)) continue;
    seen.add(callee);
    for (const slug of acceptedSlugs(rustFnBody(builtin, callee), builtin, seen)) out.add(slug);
  }
  return out;
}

/** Skill stems declared as "pub const <STEM>_SKILL_CORE" or "pub fn <stem>_skill_core[_suffix]". */
export function skillCoreStems(repo: SeamRepo): string[] {
  const stems = new Set<string>();
  for (const file of repo.files) {
    if (!file.startsWith(SKILLS_DIR) || !file.endsWith(".rs") || !isProductionRust(file)) continue;
    const code = rustProductionMask(repo.read(file) ?? "");
    for (const m of code.matchAll(/\bpub\s+const\s+([A-Z][A-Z0-9_]*?)_SKILL_CORE\b/gu)) stems.add((m[1] ?? "").toLowerCase());
    for (const m of code.matchAll(/\bpub\s+fn\s+([a-z][a-z0-9_]*?)_skill_core(?:_\w+)?\s*[<(]/gu)) stems.add(m[1] ?? "");
  }
  return [...stems].sort();
}

export function auditBuiltinSkillCoreWiring(repo: SeamRepo): string[] {
  const builtin = must(repo, SKILL_BUILTIN);
  const registry = acceptedSlugs(rustFnBody(builtin, "is_registered_built_in_skill_name"), builtin);
  const extra = rustItemText(builtin, "EXTRA_NAMED_BUILT_IN_SKILLS");
  if (extra !== undefined) for (const m of extra.matchAll(/\(\s*"([a-z][a-z0-9-]*)"/gu)) registry.add(m[1] ?? "");
  const validator = rustFnBody(must(repo, SKILL_SET_ENABLED), "validate_skill_set_enabled");
  if (validator === undefined) throw new Error("audit-unwired-seams: no validate_skill_set_enabled in " + SKILL_SET_ENABLED);
  const settable = acceptedSlugs(validator, builtin);
  const session = blankUseDeclarations(rustProductionMask(must(repo, SESSION_INSTRUCTIONS)));
  const stems = skillCoreStems(repo);
  if (stems.length === 0) throw new Error("audit-unwired-seams: no *_SKILL_CORE in " + SKILLS_DIR);
  const items: string[] = [];
  for (const stem of stems) {
    const slug = stem.replaceAll("_", "-");
    if (!registry.has(slug)) items.push("registry:" + slug);
    if (!settable.has(slug)) items.push("set_enabled:" + slug);
    const used = new RegExp("\\b(?:" + stem + "_skill_core\\w*|" + stem.toUpperCase() + "_SKILL_CORE)\\b", "u");
    if (!used.test(session)) items.push("session:" + slug);
  }
  return items;
}

// ---------- Seam C ----------

/** For each "impl <Enum> { .. }" in a defining file: the enum's functions and the variants each builds via Self::. */
export function enumHelpers(text: string): Record<string, Map<string, Set<string>>> {
  const code = rustProductionMask(text);
  const out: Record<string, Map<string, Set<string>>> = {};
  for (const impl of code.matchAll(/\bimpl\s+(DeviceActionInput|ClientFrame|HostFrame)\s*\{/gu)) {
    const open = (impl.index ?? 0) + impl[0].length - 1;
    const body = code.slice(open, closeOf(code, open));
    const map = (out[impl[1] ?? ""] ??= new Map());
    for (const fn of body.matchAll(/\bfn\s+(\w+)[^{;]*\{/gu)) {
      const fnOpen = (fn.index ?? 0) + fn[0].length - 1;
      const fnBody = body.slice(fnOpen, closeOf(body, fnOpen));
      map.set(fn[1] ?? "", new Set([...fnBody.matchAll(/\bSelf::([A-Z]\w*)/gu)].map((m) => m[1] ?? "")));
    }
  }
  return out;
}

/**
 * Shipped TypeScript/JavaScript that may send or read a wire tag (tests, generated and lifted v1 packages excluded).
 */
function isShippedClientCode(file: string): boolean {
  if (!/\.[cm]?[jt]sx?$/u.test(file) || /\.d\.[cm]?ts$/u.test(file) || isTestCode(file)) return false;
  if (/(?:^|\/)(?:node_modules|dist|build|e2e|_?generated)\//u.test(file) || /\.(?:gen|generated)\.[cm]?[jt]sx?$/u.test(file)) return false;
  return /^(?:apps\/(?:web|desktop|mobile)\/|packages\/(?!contracts-rs\/|contracts\/|shared\/|pen-protocol\/)[^/]+\/src\/)/u.test(file);
}

const TS_LITERAL = /(["'\x60])([A-Za-z_][\w]*)\1/gu;

/**
 * HostFrame tags no UI client can receive, so the TS layer does not apply (the Rust layer still does). Each entry
 * says why. An entry whose variant is gone is reported as stale:host_frame:<tag>.
 */
export const PEER_ONLY_HOST_FRAMES: Readonly<Record<string, string>> = {
  mesh_hello:
    "Peer-stream handshake between hosts: sent first on /mesh/* streams (goat2-host-ws ws/peer/*, goat2-host-memory " +
    "memory/peer.rs) and checked by goat2-host-peer hello.rs; the UI and phone sockets never carry it.",
};

/**
 * Frames only the native iOS and Android apps use, so no TypeScript names them. A native production source must still name
 * the tag (native:<kind>:<tag> when none does), and an entry whose variant is gone is reported as stale:<kind>:<tag>.
 */
export const NATIVE_ONLY_FRAMES: Readonly<Record<"client_frame" | "host_frame", Readonly<Record<string, string>>>> = {
  client_frame: {
    subscribe_fleet_summary: "The phones subscribe to the compact fleet feed; the web app and the desktop read subscribe_fleet.",
  },
  host_frame: {
    phone_alert: "The host sends it to paired phones only; the web app and the desktop raise their own notifications.",
  },
};

/** Production Swift, Kotlin and Rust of the native apps and their shared client core. */
export function isNativeClientCode(file: string): boolean {
  if (/(?:^|\/)(?:Tests?|tests?|testing)\/|(?:Tests?\.(?:swift|kt)|(?:^|[_/])tests?\.rs)$/u.test(file)) return false;
  return /^(?:apps\/mobile-ios\/Sources\/.*\.swift|apps\/mobile-android\/app\/src\/main\/.*\.kt|crates\/goat2-client-core\/src\/.*\.rs)$/u.test(file);
}

export function auditDeviceActionAndFrameParity(repo: SeamRepo): string[] {
  const device = rustEnumVariants(must(repo, DEVICE_TYPES), "DeviceActionInput");
  if (device.length === 0) throw new Error("audit-unwired-seams: no DeviceActionInput enum in " + DEVICE_TYPES);
  const frames: Record<"ClientFrame" | "HostFrame", ParsedVariant[]> = { ClientFrame: [], HostFrame: [] };
  const frameParts = repo.files.filter((f) => f.startsWith(SUBSCRIBE_DIR) && /\/(?:client|host)_frame_\w+\.rs$/u.test(f)).sort();
  for (const file of frameParts) {
    const kind = file.includes("/client_frame_") ? "ClientFrame" : "HostFrame";
    frames[kind].push(...macroPartVariants(repo.read(file) ?? ""));
  }
  if (frames.ClientFrame.length === 0 || frames.HostFrame.length === 0) throw new Error("audit-unwired-seams: no ClientFrame/HostFrame variants under " + SUBSCRIBE_DIR);

  // Constructors on the enum itself (HostFrame::computer_use_state builds Self::ComputerUseState) count when called.
  const helpers: Record<string, Map<string, Set<string>>> = { DeviceActionInput: new Map(), ClientFrame: new Map(), HostFrame: new Map() };
  for (const file of [DEVICE_TYPES, SUBSCRIBE_FILE, ...frameParts]) {
    const text = repo.read(file);
    if (text !== undefined) for (const [kind, map] of Object.entries(enumHelpers(text))) for (const [fn, vs] of map) helpers[kind]?.set(fn, vs);
  }
  const rustUses: Record<string, Set<string>> = { DeviceActionInput: new Set(), ClientFrame: new Set(), HostFrame: new Set() };
  const productionRust: string[] = [];
  for (const file of repo.files) {
    if (!file.endsWith(".rs") || !isProductionRust(file) || file === DEVICE_TYPES || file === SUBSCRIBE_FILE || file.startsWith(SUBSCRIBE_DIR)) continue;
    productionRust.push(file);
    const text = repo.read(file);
    if (text === undefined || !/\b(?:DeviceActionInput|ClientFrame|HostFrame)::/u.test(text)) continue;
    for (const m of rustProductionMask(text).matchAll(/\b(DeviceActionInput|ClientFrame|HostFrame)::(\w+)/gu)) {
      const kind = m[1] ?? "";
      const name = m[2] ?? "";
      if (/^[A-Z]/u.test(name)) rustUses[kind]?.add(name);
      else for (const v of helpers[kind]?.get(name) ?? []) rustUses[kind]?.add(v);
    }
  }
  const tsLiterals = new Set<string>();
  for (const file of repo.files) {
    if (!isShippedClientCode(file)) continue;
    for (const m of (repo.read(file) ?? "").matchAll(TS_LITERAL)) tsLiterals.add(m[2] ?? "");
  }
  const items: string[] = [];
  // Code that writes the frame by hand (push.rs builds {"type":"cards_changed",..}) uses the wire tag in a string.
  const stringTagUse = (tag: string): boolean =>
    productionRust.some((file) => {
      const text = repo.read(file);
      if (text === undefined || !text.includes(tag)) return false;
      return new RegExp('(?:"|\\\\")' + tag + '(?:"|\\\\")', "u").test(rustProductionMask(text, true));
    });
  const nativeNames = (tag: string): boolean => {
    const named = new RegExp('"' + tag + '"', "u");
    return repo.files.some((file) => isNativeClientCode(file) && named.test(repo.read(file) ?? ""));
  };
  const check = (kind: string, prefix: string, variants: ParsedVariant[], casing: "snake" | "camel") => {
    for (const variant of variants) {
      const tag = variantTag(variant, casing);
      if (!rustUses[kind]?.has(variant.name) && !stringTagUse(tag)) items.push("rust:" + prefix + ":" + variant.name);
      const peerOnly = kind === "HostFrame" && Object.hasOwn(PEER_ONLY_HOST_FRAMES, tag);
      const nativeOnly = kind !== "DeviceActionInput" && Object.hasOwn(NATIVE_ONLY_FRAMES[prefix as keyof typeof NATIVE_ONLY_FRAMES], tag);
      if (nativeOnly) {
        if (!nativeNames(tag)) items.push("native:" + prefix + ":" + tag);
      } else if (!peerOnly && !tsLiterals.has(tag)) items.push("ts:" + prefix + ":" + tag);
    }
  };
  check("DeviceActionInput", "device_action", device, "camel");
  check("ClientFrame", "client_frame", frames.ClientFrame, "snake");
  check("HostFrame", "host_frame", frames.HostFrame, "snake");
  const hostTags = new Set(frames.HostFrame.map((v) => variantTag(v, "snake")));
  for (const tag of Object.keys(PEER_ONLY_HOST_FRAMES)) if (!hostTags.has(tag)) items.push("stale:host_frame:" + tag);
  for (const tag of Object.keys(NATIVE_ONLY_FRAMES.host_frame)) if (!hostTags.has(tag)) items.push("stale:host_frame:" + tag);
  const clientTags = new Set(frames.ClientFrame.map((v) => variantTag(v, "snake")));
  for (const tag of Object.keys(NATIVE_ONLY_FRAMES.client_frame)) if (!clientTags.has(tag)) items.push("stale:client_frame:" + tag);
  return items;
}

// ---------- Seam D ----------

const EXPORT_DECL = /^export\s+(?:declare\s+)?(?:async\s+)?(?:function\s*\*?|const\s+enum|const|let|var|abstract\s+class|class|enum)\s+([A-Za-z_$][\w$]*)/gmu;
const NOT_IMPLEMENTED_THROW = /\bthrow\s+new\s+Error\s*\(\s*(["'\x60])([^"'\x60\n]*?\b(?:not\s+(?:yet\s+)?implemented|unimplemented)\b[^"'\x60\n]*)\1/giu;
/** Authored TS whose exports should be used: budgeted product code in apps/ and packages/ (scripts export for tests). */
export function isOrphanScanned(file: string): boolean {
  return /\.[cm]?tsx?$/u.test(file) && isBudgetedFile(file) && !isTestCode(file) && /^(?:apps|packages)\//u.test(file);
}
/** Code that can consume an export: every non-test code file outside generated output (lifted v1 code included). */
export function isExportConsumer(file: string): boolean {
  if (!/\.[cm]?[jt]sx?$/u.test(file) || /\.d\.[cm]?ts$/u.test(file) || isTestCode(file)) return false;
  return !/(?:^|\/)(?:node_modules|dist|build|e2e|_?generated)\//u.test(file) && !/\.(?:gen|generated)\.[cm]?[jt]sx?$/u.test(file);
}

export function auditTsOrphanExportsAndStubs(repo: SeamRepo): string[] {
  const exports: { file: string; name: string }[] = [];
  const items: string[] = [];
  const texts = new Map<string, string>();
  for (const file of repo.files) {
    if (!isExportConsumer(file) && !isOrphanScanned(file)) continue;
    const text = repo.read(file);
    if (text === undefined) continue;
    texts.set(file, text);
    if (!isOrphanScanned(file)) continue;
    for (const m of text.matchAll(EXPORT_DECL)) exports.push({ file, name: m[1] ?? "" });
    for (const m of text.matchAll(NOT_IMPLEMENTED_THROW)) items.push("stub:" + file + "#" + (m[2] ?? "").trim());
  }
  const wanted = new Set(exports.map((e) => e.name));
  // name -> files that mention it, and per-file mention counts for the declaring files.
  const mentionedIn = new Map<string, Set<string>>();
  const ownCounts = new Map<string, number>();
  const declaring = new Set(exports.map((e) => e.file));
  for (const [file, text] of texts) {
    const consumer = isExportConsumer(file);
    const own = declaring.has(file);
    if (!consumer && !own) continue;
    for (const m of text.matchAll(/[A-Za-z_$][\w$]*/gu)) {
      const word = m[0];
      if (!wanted.has(word)) continue;
      if (consumer) {
        let set = mentionedIn.get(word);
        if (!set) mentionedIn.set(word, (set = new Set()));
        set.add(file);
      }
      if (own) ownCounts.set(file + "#" + word, (ownCounts.get(file + "#" + word) ?? 0) + 1);
    }
  }
  for (const { file, name } of exports) {
    const others = [...(mentionedIn.get(name) ?? [])].some((f) => f !== file);
    if (!others && (ownCounts.get(file + "#" + name) ?? 0) <= 1) items.push("orphan:" + file + "#" + name);
  }
  return items;
}

// ---------- Runner and ratchet ----------

export function auditUnwiredSeams(repo: SeamRepo): SeamResult[] {
  const run: Record<SeamId, (r: SeamRepo) => string[]> = {
    "phone-command-wiring": auditPhoneCommandWiring,
    "builtin-skill-core-wiring": auditBuiltinSkillCoreWiring,
    "device-action-and-frame-parity": auditDeviceActionAndFrameParity,
    "ts-orphan-exports-and-stubs": auditTsOrphanExportsAndStubs,
  };
  try {
    return SEAM_IDS.map((id) => ({ id, items: [...new Set(run[id](repo))].sort() }));
  } finally {
    maskCache.clear();
  }
}

export interface SeamBaselineEntry {
  count: number;
  description: string;
  items: string[];
}
export interface SeamBaseline {
  baselineCommit: string;
  seams: Record<SeamId, SeamBaselineEntry>;
}

export interface SeamEvaluation {
  readonly id: SeamId;
  readonly current: number;
  readonly max: number;
  /** Items not in the baseline: each one fails the run, even when the count did not rise. */
  readonly added: readonly string[];
  /** Baseline items no longer found. */
  readonly removed: readonly string[];
  readonly status: "pass" | "improved" | "fail";
}

export function evaluateSeams(results: readonly SeamResult[], baseline: SeamBaseline): SeamEvaluation[] {
  return results.map(({ id, items }) => {
    const entry = baseline.seams[id];
    if (entry === undefined) throw new Error("scripts/unwired-seams-baseline.json has no entry for " + id);
    const known = new Set(entry.items);
    const now = new Set(items);
    const added = items.filter((item) => !known.has(item));
    const removed = entry.items.filter((item) => !now.has(item));
    const status = items.length > entry.count || added.length > 0 ? "fail" : items.length < entry.count ? "improved" : "pass";
    return { id, current: items.length, max: entry.count, added, removed, status };
  });
}

export function baselineFrom(results: readonly SeamResult[], baselineCommit: string): SeamBaseline {
  const seams = {} as Record<SeamId, SeamBaselineEntry>;
  for (const { id, items } of results) seams[id] = { count: items.length, description: SEAM_DESCRIPTIONS[id], items: [...items] };
  return { baselineCommit, seams };
}

/**
 * The lowered baseline for --update-baseline. It only removes items: it throws when a seam count is above its baseline
 * or a seam has an item the baseline lacks (a swap at the same count), so a new gap enters only by a hand edit.
 */
export function updateBaseline(results: readonly SeamResult[], baseline: SeamBaseline): SeamBaseline {
  const raised = evaluateSeams(results, baseline).filter((e) => e.current > e.max || e.added.length > 0);
  if (raised.length > 0) {
    const detail = (e: SeamEvaluation) => e.id + " (" + e.max + " -> " + e.current + (e.added.length > 0 ? ", new: " + e.added.join(", ") : "") + ")";
    throw new Error("refusing to raise the baseline for " + raised.map(detail).join("; ") + "; wire the new items instead");
  }
  return baselineFrom(results, baseline.baselineCommit);
}

export function formatSeamReport(evaluations: readonly SeamEvaluation[], elapsedMs: number, verbose = false): string {
  const lines = ["Unwired seams (scripts/audit-unwired-seams.ts, " + elapsedMs + " ms):"];
  for (const e of evaluations) {
    const label = e.status === "fail" ? "FAIL" : e.status === "improved" ? "IMPROVED" : "PASS";
    lines.push("  [" + label.padEnd(9) + "] " + e.id.padEnd(32) + " " + String(e.current).padStart(4) + " / " + e.max);
    for (const item of e.added) lines.push("      + new unwired: " + item);
    if (verbose || e.status !== "fail") for (const item of e.removed) lines.push("      - wired now: " + item);
  }
  if (evaluations.some((e) => e.status === "fail")) {
    lines.push("", "A seam gained unwired items: wire them through every layer (or remove the variant). The baseline only goes down.");
  } else if (evaluations.some((e) => e.status === "improved" || e.removed.length > 0)) {
    lines.push("", "Tip: unwired items went away; run \x60node scripts/audit-unwired-seams.ts --update-baseline\x60 to lock in the gains.");
  }
  return lines.join("\n");
}

