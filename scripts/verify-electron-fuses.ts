#!/usr/bin/env node
// Verifies GOAT 2's @electron/fuses 7 security locks,
// ASAR integrity metadata, and 5-plist minimal macOS entitlements (0% disable-library-validation).
//
// Usage:
//   node scripts/verify-electron-fuses.ts
//   node scripts/verify-electron-fuses.ts --app "<path to .app or Electron binary>"
//   node scripts/verify-electron-fuses.ts --app "<path>" --allow-dev-inspect
//   node scripts/verify-electron-fuses.ts --app "<path>" --expect-run-as-node=enabled|disabled|any
//   node scripts/verify-electron-fuses.ts --json
import { execFileSync } from "node:child_process";
import { closeSync, existsSync, openSync, readdirSync, readFileSync, readSync, statSync } from "node:fs";
import { basename, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import {
  ELECTRON_FUSE_SPECS,
  expectedElectronFuseStates,
  formatFuseState,
  FuseState,
  FuseV1Options,
  readElectronFuseWire,
} from "../apps/desktop/scripts/electron-fuses-config.ts";
import {
  ASAR_INTEGRITY_ALGORITHM,
  isExcludedAsarEntry,
  readAsarHeader,
  type AsarDirectoryEntry,
} from "../apps/desktop/scripts/pack-app-asar.ts";
import { MAC_ENTITLEMENT_FILENAMES, type MacEntitlementRole } from "../apps/desktop/scripts/sign-macos-ad-hoc.ts";
import {
  APPLE_EVENTS_ENTITLEMENT_KEY,
  CAMERA_ENTITLEMENT_KEY,
  MAIN_ONLY_ENTITLEMENT_KEYS,
  misplacedMainOnlyKeys,
} from "./lib/mac-main-only-entitlements.ts";

export { CAMERA_ENTITLEMENT_KEY };
export const DISABLE_LIBRARY_VALIDATION_KEY = "com.apple.security.cs.disable-library-validation";

export const FORBIDDEN_MAC_ENTITLEMENTS: readonly string[] = [
  DISABLE_LIBRARY_VALIDATION_KEY,
  "com.apple.security.cs.allow-unsigned-executable-memory",
  "com.apple.security.cs.allow-dyld-environment-variables",
  "com.apple.security.cs.debugger",
] as const;

export interface RequiredEntitlementPlistSpec {
  readonly role: MacEntitlementRole;
  readonly filename: string;
  readonly allowedTrueKeys: readonly string[];
}

export const REQUIRED_MAC_ENTITLEMENT_PLISTS: readonly RequiredEntitlementPlistSpec[] = [
  {
    role: "main",
    filename: MAC_ENTITLEMENT_FILENAMES.main,
    allowedTrueKeys: [
      "com.apple.security.cs.allow-jit",
      "com.apple.security.device.audio-input",
      CAMERA_ENTITLEMENT_KEY,
      APPLE_EVENTS_ENTITLEMENT_KEY,
    ],
  },
  {
    role: "helper",
    filename: MAC_ENTITLEMENT_FILENAMES.helper,
    allowedTrueKeys: ["com.apple.security.cs.allow-jit", "com.apple.security.device.audio-input"],
  },
  {
    role: "gpu",
    filename: MAC_ENTITLEMENT_FILENAMES.gpu,
    allowedTrueKeys: ["com.apple.security.cs.allow-jit"],
  },
  {
    role: "renderer",
    filename: MAC_ENTITLEMENT_FILENAMES.renderer,
    allowedTrueKeys: ["com.apple.security.cs.allow-jit"],
  },
  {
    role: "plugin",
    filename: MAC_ENTITLEMENT_FILENAMES.plugin,
    allowedTrueKeys: [],
  },
] as const;

export type RunAsNodeExpectation = "enabled" | "disabled" | "any";

export interface ParsedPlistResult {
  readonly valid: boolean;
  readonly error?: string;
  readonly keys: readonly string[];
  readonly trueKeys: readonly string[];
  readonly falseKeys: readonly string[];
}

export interface PlistAuditEntry {
  readonly role: MacEntitlementRole | "extra";
  readonly filename: string;
  readonly filePath: string;
  readonly exists: boolean;
  readonly trueKeys: readonly string[];
  readonly hasDisableLibraryValidation: boolean;
  readonly issues: readonly string[];
}

export interface EntitlementsAuditResult {
  readonly ok: boolean;
  readonly resourcesDir: string;
  readonly plists: readonly PlistAuditEntry[];
  readonly requiredPlistCount: number;
  readonly disableLibraryValidationCount: number;
  readonly disableLibraryValidationPercent: number;
  readonly issues: readonly string[];
}

export interface FuseCheckEntry {
  readonly name: string;
  readonly category: "security-lock" | "decision-b1";
  readonly expected: string;
  readonly actual: string;
  readonly ok: boolean;
  readonly rationale: string;
}

export interface FuseAuditResult {
  readonly ok: boolean;
  readonly checks: readonly FuseCheckEntry[];
  readonly issues: readonly string[];
}

export interface AsarAuditResult {
  readonly ok: boolean;
  readonly archivePath: string;
  readonly expectedHeaderHash?: string;
  readonly actualHeaderHash?: string;
  readonly issues: readonly string[];
}

export interface SignedEntitlementsAuditEntry {
  readonly target: string;
  readonly trueKeys: readonly string[];
  readonly hasDisableLibraryValidation: boolean;
  readonly issues: readonly string[];
}

export interface SignedEntitlementsAuditResult {
  readonly ok: boolean;
  readonly entries: readonly SignedEntitlementsAuditEntry[];
  readonly disableLibraryValidationCount: number;
  readonly issues: readonly string[];
}

export interface VerifyElectronFusesOptions {
  readonly appPath?: string;
  readonly entitlementsDir?: string;
  readonly extraEntitlementPlists?: readonly string[];
  readonly allowDevInspect?: boolean;
  readonly expectRunAsNode?: RunAsNodeExpectation;
  readonly skipCodesign?: boolean;
}

export interface FullVerificationReport {
  readonly ok: boolean;
  readonly entitlements: EntitlementsAuditResult;
  readonly fuses?: FuseAuditResult;
  readonly asar?: AsarAuditResult;
  readonly signedEntitlements?: SignedEntitlementsAuditResult;
  readonly helperRuntimes?: HelperRuntimeAuditResult;
  readonly issues: readonly string[];
}

/** Parses top-level XML plist `<key>` entries and their boolean values, rejecting malformed plists. */
export function parsePlistBooleanKeys(xml: string): ParsedPlistResult {
  const withoutComments = xml.replace(/<!--[\s\S]*?-->/gu, "");
  if (!/<plist\b/u.test(withoutComments) || !/<\/plist>/u.test(withoutComments)) {
    return { valid: false, error: "missing <plist> root element", keys: [], trueKeys: [], falseKeys: [] };
  }
  const hasEmptyDict = /<dict\s*\/>/u.test(withoutComments);
  const dictMatch = /<dict\b[^>]*>([\s\S]*?)<\/dict>/u.exec(withoutComments);
  if (!hasEmptyDict && dictMatch === null) {
    return { valid: false, error: "missing <dict> element", keys: [], trueKeys: [], falseKeys: [] };
  }
  if (hasEmptyDict && dictMatch === null) {
    return { valid: true, keys: [], trueKeys: [], falseKeys: [] };
  }
  const body = dictMatch?.[1] ?? "";
  if (/<dict\b/u.test(body)) {
    // The match ends at the first </dict>, so keys after a nested dictionary would go unseen.
    return { valid: false, error: "nested <dict> is not supported", keys: [], trueKeys: [], falseKeys: [] };
  }
  const keys: string[] = [];
  const trueKeys: string[] = [];
  const falseKeys: string[] = [];
  const keyTagRe = /<key>\s*([^<]+?)\s*<\/key>\s*(<true\s*\/>|<false\s*\/>|<[^>]+>)/gu;
  let match: RegExpExecArray | null = keyTagRe.exec(body);
  while (match !== null) {
    const key = match[1]?.trim();
    const valueTag = match[2]?.trim();
    if (key !== undefined && key !== "") {
      keys.push(key);
      if (valueTag !== undefined && /^<true\s*\/>$/u.test(valueTag)) {
        trueKeys.push(key);
      } else if (valueTag !== undefined && /^<false\s*\/>$/u.test(valueTag)) {
        falseKeys.push(key);
      }
    }
    match = keyTagRe.exec(body);
  }
  const allKeyTags = body.match(/<key>/gu)?.length ?? 0;
  if (allKeyTags !== keys.length) {
    return {
      valid: false,
      error: `unparsed <key> entry in plist (${keys.length} parsed of ${allKeyTags})`,
      keys,
      trueKeys,
      falseKeys,
    };
  }
  return { valid: true, keys, trueKeys, falseKeys };
}

/** Verifies the 5-plist minimal macOS entitlements set and enforces 0% disable-library-validation. */
export function verifyMacEntitlementPlists(
  resourcesDir: string,
  extraPlists: readonly string[] = [],
): EntitlementsAuditResult {
  const dir = resolve(resourcesDir);
  const plists: PlistAuditEntry[] = [];
  const issues: string[] = [];

  for (const spec of REQUIRED_MAC_ENTITLEMENT_PLISTS) {
    const filePath = join(dir, spec.filename);
    const entryIssues: string[] = [];
    if (!existsSync(filePath)) {
      entryIssues.push(`missing required macOS entitlements plist: ${spec.filename}`);
      issues.push(...entryIssues);
      plists.push({
        role: spec.role,
        filename: spec.filename,
        filePath,
        exists: false,
        trueKeys: [],
        hasDisableLibraryValidation: false,
        issues: entryIssues,
      });
      continue;
    }

    const xml = readFileSync(filePath, "utf8");
    const parsed = parsePlistBooleanKeys(xml);
    if (!parsed.valid) {
      entryIssues.push(`${spec.filename}: invalid XML plist (${parsed.error ?? "parse error"})`);
    }
    const hasDisableLibVal = parsed.keys.includes(DISABLE_LIBRARY_VALIDATION_KEY);
    for (const forbidden of FORBIDDEN_MAC_ENTITLEMENTS) {
      if (parsed.keys.includes(forbidden)) {
        entryIssues.push(`${spec.filename}: forbidden entitlement present (${forbidden})`);
      }
    }
    if (spec.role !== "main") {
      for (const key of misplacedMainOnlyKeys(parsed.keys, spec.filename)) {
        entryIssues.push(`${spec.filename}: only the main app may claim ${key}`);
      }
    }
    const allowed = new Set(spec.allowedTrueKeys);
    for (const key of parsed.trueKeys) {
      if (!allowed.has(key) && !FORBIDDEN_MAC_ENTITLEMENTS.includes(key) && !MAIN_ONLY_ENTITLEMENT_KEYS.includes(key)) {
        entryIssues.push(`${spec.filename}: unexpected entitlement key (${key})`);
      }
    }
    issues.push(...entryIssues);
    plists.push({
      role: spec.role,
      filename: spec.filename,
      filePath,
      exists: true,
      trueKeys: parsed.trueKeys,
      hasDisableLibraryValidation: hasDisableLibVal,
      issues: entryIssues,
    });
  }

  for (const extraPath of extraPlists) {
    const resolvedExtra = resolve(extraPath);
    if (!existsSync(resolvedExtra)) continue;
    const filename = basename(resolvedExtra);
    const xml = readFileSync(resolvedExtra, "utf8");
    const parsed = parsePlistBooleanKeys(xml);
    const entryIssues: string[] = [];
    if (!parsed.valid) {
      entryIssues.push(`${resolvedExtra}: invalid XML plist (${parsed.error ?? "parse error"})`);
    }
    const hasDisableLibVal = parsed.keys.includes(DISABLE_LIBRARY_VALIDATION_KEY);
    if (hasDisableLibVal) {
      entryIssues.push(`${resolvedExtra}: forbidden entitlement present (${DISABLE_LIBRARY_VALIDATION_KEY})`);
    }
    for (const key of misplacedMainOnlyKeys(parsed.keys, filename)) {
      if (key === APPLE_EVENTS_ENTITLEMENT_KEY && resolvedExtra === COMPUTER_USE_HELPER_PLIST) continue;
      entryIssues.push(`${resolvedExtra}: only the main app may claim ${key}`);
    }
    issues.push(...entryIssues);
    plists.push({
      role: "extra",
      filename,
      filePath: resolvedExtra,
      exists: true,
      trueKeys: parsed.trueKeys,
      hasDisableLibraryValidation: hasDisableLibVal,
      issues: entryIssues,
    });
  }

  const requiredEntries = plists.filter((p) => p.role !== "extra");
  const disableLibraryValidationCount = requiredEntries.filter((p) => p.hasDisableLibraryValidation).length;
  const requiredPlistCount = REQUIRED_MAC_ENTITLEMENT_PLISTS.length;
  const disableLibraryValidationPercent =
    requiredPlistCount === 0 ? 0 : Math.round((disableLibraryValidationCount / requiredPlistCount) * 100);

  return {
    ok: issues.length === 0 && disableLibraryValidationCount === 0,
    resourcesDir: dir,
    plists,
    requiredPlistCount,
    disableLibraryValidationCount,
    disableLibraryValidationPercent,
    issues,
  };
}

/** Verifies a parsed Electron fuse wire against the security locks and RunAsNode expectation. */
export function verifyFuseWireStates(
  wire: Readonly<Record<number, number>>,
  options: { readonly allowDevInspect?: boolean; readonly expectRunAsNode?: RunAsNodeExpectation } = {},
): FuseAuditResult {
  const allowDevInspect = options.allowDevInspect ?? false;
  const expectRunAsNode = options.expectRunAsNode ?? "disabled";
  const expectedStates = expectedElectronFuseStates({
    allowDevInspect,
    runAsNode: expectRunAsNode !== "disabled",
  });

  const checks: FuseCheckEntry[] = [];
  const issues: string[] = [];

  for (const item of expectedStates) {
    const actualRaw = wire[item.spec.option];
    const actual = formatFuseState(actualRaw);
    if (item.spec.name === "RunAsNode" && expectRunAsNode === "any") {
      checks.push({
        name: item.spec.name,
        category: item.spec.category,
        expected: "ENABLE|DISABLE (B1)",
        actual,
        ok: actual === "ENABLE" || actual === "DISABLE",
        rationale: item.spec.rationale,
      });
      if (actual !== "ENABLE" && actual !== "DISABLE") {
        issues.push(`RunAsNode has unexpected wire state ${actual}`);
      }
      continue;
    }
    const expected = formatFuseState(item.expectedState);
    const ok = actualRaw === item.expectedState;
    checks.push({
      name: item.spec.name,
      category: item.spec.category,
      expected,
      actual,
      ok,
      rationale: item.spec.rationale,
    });
    if (!ok) {
      issues.push(`${item.spec.name}: actual ${actual}, expected ${expected}`);
    }
  }

  return {
    ok: issues.length === 0,
    checks,
    issues,
  };
}

export interface AsarIntegrityEntry {
  readonly algorithm?: string;
  readonly hash?: string;
  readonly error?: string;
}

/** Reads Info.plist ElectronAsarIntegrity[archiveKey] from an already parsed Info.plist. */
/**
 * The Node helpers a packaged app may carry in its resources folder, and whether the app starts each one on the Node
 * it ships beside them (<resources>/node/bin/node, Windows node\node.exe; goat2-engine-api process::bundled_node)
 * instead of on its own binary as Node. A helper that moves to the shipped Node flips its flag; a helper that is
 * removed from the app drops out of the bundle and so out of the check. Empty since the forge helper (Step 6B) and the
 * engine helper (Node Exit EH-2) were retired; a future helper adds itself here.
 */
export interface BundledNodeHelper {
  readonly dir: string;
  readonly onShippedNode: boolean;
}
export const BUNDLED_NODE_HELPERS: readonly BundledNodeHelper[] = [];

export interface HelperRuntimeAuditResult {
  readonly ok: boolean;
  /** Helpers found in the resources folder. */
  readonly helpers: readonly string[];
  readonly shippedNode: boolean;
  readonly issues: readonly string[];
}

/**
 * With the RunAsNode fuse off the app's binary ignores ELECTRON_RUN_AS_NODE and starts the app instead of a helper
 * (scripts/prove-electron-fuses.ts, case release-helper). So a fuse-off app passes only when every Node helper it
 * carries starts on the shipped Node and that Node is there.
 */
export function verifyHelperRuntimes(
  resourcesDir: string,
  runAsNodeWire: number | undefined,
  platform: NodeJS.Platform = process.platform,
  exists: (path: string) => boolean = existsSync,
  helpers: readonly BundledNodeHelper[] = BUNDLED_NODE_HELPERS,
): HelperRuntimeAuditResult {
  const nodeRel = platform === "win32" ? "node/node.exe" : "node/bin/node";
  const shippedNode = exists(join(resourcesDir, ...nodeRel.split("/")));
  const present = helpers.filter((helper) => exists(join(resourcesDir, helper.dir, "dist", "main.js")));
  const issues: string[] = [];
  if (runAsNodeWire === FuseState.DISABLE) {
    for (const helper of present) {
      if (!helper.onShippedNode) {
        issues.push(`${helper.dir} starts on the app's binary as Node: it cannot start with the RunAsNode fuse off`);
      } else if (!shippedNode) {
        issues.push(`${helper.dir} needs the shipped Node at ${nodeRel} with the RunAsNode fuse off`);
      }
    }
  }
  return { ok: issues.length === 0, helpers: present.map((helper) => helper.dir), shippedNode, issues };
}


export function asarIntegrityFromInfoPlist(parsed: unknown, archiveKey: string): AsarIntegrityEntry {
  if (typeof parsed !== "object" || parsed === null) {
    return { error: "Info.plist did not parse to an object" };
  }
  const integrityMap = (parsed as Record<string, unknown>).ElectronAsarIntegrity;
  if (typeof integrityMap !== "object" || integrityMap === null) {
    return { error: "Info.plist missing ElectronAsarIntegrity dictionary" };
  }
  const entry = (integrityMap as Record<string, unknown>)[archiveKey];
  if (typeof entry !== "object" || entry === null) {
    return { error: `Info.plist ElectronAsarIntegrity missing entry for ${archiveKey}` };
  }
  const record = entry as Record<string, unknown>;
  return {
    ...(typeof record.algorithm === "string" ? { algorithm: record.algorithm } : {}),
    ...(typeof record.hash === "string" ? { hash: record.hash } : {}),
  };
}

function readInfoPlistAsarIntegrity(infoPlistPath: string, archiveKey: string): AsarIntegrityEntry {
  if (!existsSync(infoPlistPath)) {
    return { error: `Info.plist not found: ${infoPlistPath}` };
  }
  if (process.platform === "darwin") {
    try {
      const jsonOut = execFileSync("/usr/bin/plutil", ["-convert", "json", "-o", "-", infoPlistPath], {
        encoding: "utf8",
      });
      return asarIntegrityFromInfoPlist(JSON.parse(jsonOut), archiveKey);
    } catch (error) {
      return { error: `plutil failed to read Info.plist: ${error instanceof Error ? error.message : String(error)}` };
    }
  }
  const xml = readFileSync(infoPlistPath, "utf8");
  const escapedKey = archiveKey.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");
  const entryRe = new RegExp(
    `<key>\\s*${escapedKey}\\s*</key>\\s*<dict>([\\s\\S]*?)</dict>`,
    "u",
  );
  const match = entryRe.exec(xml);
  if (match === null) {
    return { error: `Info.plist ElectronAsarIntegrity missing entry for ${archiveKey}` };
  }
  const body = match[1] ?? "";
  const algorithm = /<key>\s*algorithm\s*<\/key>\s*<string>\s*([^<]+?)\s*<\/string>/u.exec(body)?.[1];
  const hash = /<key>\s*hash\s*<\/key>\s*<string>\s*([^<]+?)\s*<\/string>/u.exec(body)?.[1];
  return {
    ...(algorithm !== undefined ? { algorithm } : {}),
    ...(hash !== undefined ? { hash } : {}),
  };
}

function findExcludedAsarPaths(dir: AsarDirectoryEntry, prefix = ""): string[] {
  const hits: string[] = [];
  for (const [name, node] of Object.entries(dir.files)) {
    const rel = prefix === "" ? name : `${prefix}/${name}`;
    const isDirectory = "files" in node;
    if (isExcludedAsarEntry(name, isDirectory)) {
      hits.push(rel);
      continue;
    }
    if (isDirectory) {
      hits.push(...findExcludedAsarPaths(node, rel));
    }
  }
  return hits;
}

/**
 * Verifies Resources/app.asar exists (with no unpacked Resources/app and no Electron default_app.asar) and matches
 * Info.plist ElectronAsarIntegrity. integrity: the entry from an Info.plist the caller already parsed (release
 * verification reads it through its own runner); without it the bundle's Info.plist is read here.
 */
export function verifyAsarBundleIntegrity(appPath: string, integrity?: AsarIntegrityEntry): AsarAuditResult {
  const resolvedApp = resolve(appPath);
  const resourcesDir = join(resolvedApp, "Contents", "Resources");
  const archivePath = join(resourcesDir, "app.asar");
  const unpackedAppDir = join(resourcesDir, "app");
  const infoPlistPath = join(resolvedApp, "Contents", "Info.plist");
  const issues: string[] = [];

  if (existsSync(unpackedAppDir)) {
    issues.push(`unpacked Resources/app directory still exists alongside OnlyLoadAppFromAsar: ${unpackedAppDir}`);
  }
  if (existsSync(join(resourcesDir, "default_app.asar"))) {
    issues.push("Electron's default_app.asar still ships in Resources");
  }
  if (!existsSync(archivePath)) {
    issues.push(`missing Resources/app.asar archive: ${archivePath}`);
    return { ok: false, archivePath, issues };
  }

  let actualHeaderHash: string | undefined;
  try {
    const parsed = readAsarHeader(archivePath);
    actualHeaderHash = parsed.headerHash;
    const forbiddenEntries = findExcludedAsarPaths(parsed.header);
    if (forbiddenEntries.length > 0) {
      issues.push(
        `app.asar contains forbidden packaging hygiene entries: ${forbiddenEntries.slice(0, 10).join(", ")}`,
      );
    }
  } catch (error) {
    issues.push(error instanceof Error ? error.message : String(error));
    return { ok: false, archivePath, issues };
  }

  const plistEntry = integrity ?? readInfoPlistAsarIntegrity(infoPlistPath, "Resources/app.asar");
  if (plistEntry.error !== undefined) {
    issues.push(plistEntry.error);
  } else {
    if (plistEntry.algorithm !== ASAR_INTEGRITY_ALGORITHM) {
      issues.push(
        `ElectronAsarIntegrity algorithm is ${String(plistEntry.algorithm)}, expected ${ASAR_INTEGRITY_ALGORITHM}`,
      );
    }
    if (plistEntry.hash !== actualHeaderHash) {
      issues.push(
        `ElectronAsarIntegrity hash mismatch: Info.plist has ${String(plistEntry.hash)}, app.asar header is ${actualHeaderHash}`,
      );
    }
  }

  return {
    ok: issues.length === 0,
    archivePath,
    ...(plistEntry.hash !== undefined ? { expectedHeaderHash: plistEntry.hash } : {}),
    actualHeaderHash,
    issues,
  };
}

const MACH_O_MAGICS: ReadonlySet<number> = new Set([0xfeedface, 0xfeedfacf, 0xcefaedfe, 0xcffaedfe, 0xcafebabe, 0xcafebabf]);

function isMachOFile(path: string): boolean {
  const head = Buffer.alloc(4);
  const fd = openSync(path, "r");
  try {
    return readSync(fd, head, 0, 4, 0) === 4 && MACH_O_MAGICS.has(head.readUInt32BE(0));
  } finally {
    closeSync(fd);
  }
}

/**
 * Every Mach-O file of a macOS .app except its main executable: helpers, Contents/Resources/bin, the shipped Node,
 * frameworks and unpacked modules. Each carries its own signature and so its own entitlements. Links are not followed.
 */
export function listNestedMachOFiles(appPath: string, mainExecutable: string | undefined): readonly string[] {
  const contents = join(resolve(appPath), "Contents");
  const main = mainExecutable === undefined ? undefined : join(contents, "MacOS", mainExecutable);
  const found: string[] = [];
  const walk = (dir: string): void => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) walk(path);
      else if (entry.isFile() && path !== main && isMachOFile(path)) found.push(path);
    }
  };
  if (existsSync(contents)) walk(contents);
  return found.sort();
}

/** The entitlements XML in a file's signature: empty when it claims none or is not signed. Throws when unreadable. */
function readEmbeddedEntitlements(target: string): string {
  try {
    return execFileSync("/usr/bin/codesign", ["-d", "--entitlements", ":-", target], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
  } catch (error) {
    const stderr = String((error as { readonly stderr?: unknown }).stderr ?? "");
    if (stderr.includes("code object is not signed at all")) return "";
    throw error;
  }
}

function readMainExecutableName(appPath: string): string {
  return execFileSync("/usr/bin/plutil", ["-extract", "CFBundleExecutable", "raw", "-o", "-", join(appPath, "Contents", "Info.plist")], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  }).trim();
}

export interface SignedEntitlementsSource {
  readonly mainExecutable: (appPath: string) => string;
  readonly entitlements: (target: string) => string;
}

/**
 * Verifies the entitlements in the signatures of a macOS .app and of every Mach-O file inside it: none may disable
 * library validation or claim another forbidden key, and only the main executable may claim the camera or Apple Events
 * (Apple Events also the computer use helper, see misplacedMainOnlyKeys).
 */
export function verifySignedAppEntitlements(
  appPath: string,
  source: SignedEntitlementsSource = { mainExecutable: readMainExecutableName, entitlements: readEmbeddedEntitlements },
): SignedEntitlementsAuditResult {
  const resolvedApp = resolve(appPath);
  const nodePath = join(resolvedApp, "Contents", "Resources", "node", "bin", "node");
  const targets = [resolvedApp, ...listNestedMachOFiles(resolvedApp, source.mainExecutable(resolvedApp))];
  const nameOf = (target: string): string => (target === resolvedApp ? basename(target) : target.slice(resolvedApp.length + sep.length));

  const entries: SignedEntitlementsAuditEntry[] = [];
  const issues: string[] = [];

  for (const target of targets) {
    const targetIssues: string[] = [];
    let xml = "";
    try {
      xml = source.entitlements(target);
    } catch (error) {
      targetIssues.push(
        `codesign -d --entitlements failed for ${nameOf(target)}: ${error instanceof Error ? error.message : String(error)}`,
      );
      issues.push(...targetIssues);
      entries.push({
        target,
        trueKeys: [],
        hasDisableLibraryValidation: false,
        issues: targetIssues,
      });
      continue;
    }

    const parsed = xml.trim() === "" ? { valid: true, keys: [], trueKeys: [], falseKeys: [] } : parsePlistBooleanKeys(xml);
    if (!parsed.valid) {
      targetIssues.push(`${nameOf(target)}: invalid embedded entitlements XML (${parsed.error ?? "parse error"})`);
    }
    if (target === nodePath && !parsed.trueKeys.includes("com.apple.security.cs.allow-jit")) {
      targetIssues.push("bundled Node is missing the allow-jit entitlement");
    }
    if (target === nodePath && parsed.trueKeys.some((key) => key !== "com.apple.security.cs.allow-jit")) {
      targetIssues.push("bundled Node has unexpected enabled entitlements");
    }
    const hasDisableLibVal = parsed.keys.includes(DISABLE_LIBRARY_VALIDATION_KEY);
    for (const forbidden of FORBIDDEN_MAC_ENTITLEMENTS) {
      if (parsed.keys.includes(forbidden)) {
        targetIssues.push(`${nameOf(target)}: forbidden embedded entitlement (${forbidden})`);
      }
    }
    if (target !== resolvedApp) {
      for (const key of misplacedMainOnlyKeys(parsed.keys, nameOf(target).replaceAll(sep, "/"))) {
        targetIssues.push(`${nameOf(target)}: only the main app may claim ${key}`);
      }
    }
    issues.push(...targetIssues);
    entries.push({
      target,
      trueKeys: parsed.trueKeys,
      hasDisableLibraryValidation: hasDisableLibVal,
      issues: targetIssues,
    });
  }

  const disableLibraryValidationCount = entries.filter((e) => e.hasDisableLibraryValidation).length;
  return {
    ok: issues.length === 0 && disableLibraryValidationCount === 0,
    entries,
    disableLibraryValidationCount,
    issues,
  };
}

const DEFAULT_REPO_ROOT = resolve(fileURLToPath(new URL(".", import.meta.url)), "..");
const DEFAULT_ENTITLEMENTS_DIR = join(DEFAULT_REPO_ROOT, "apps", "desktop", "resources");
const COMPUTER_USE_HELPER_PLIST = join(DEFAULT_REPO_ROOT, "apps", "desktop", "native", "computer-use-helper", "entitlements.plist");
const DEFAULT_EXTRA_PLISTS = [
  COMPUTER_USE_HELPER_PLIST,
];

/** Runs the full verification suite: 5-plist minimal entitlements, and (when --app is given) binary fuses, ASAR integrity, and codesign entitlements. */
export async function verifyElectronFusesAndEntitlements(
  options: VerifyElectronFusesOptions = {},
): Promise<FullVerificationReport> {
  const entitlementsDir = options.entitlementsDir ?? DEFAULT_ENTITLEMENTS_DIR;
  const extraPlists = options.extraEntitlementPlists ?? (options.entitlementsDir === undefined ? DEFAULT_EXTRA_PLISTS : []);
  const entitlements = verifyMacEntitlementPlists(entitlementsDir, extraPlists);
  const allIssues: string[] = [...entitlements.issues];

  let fuses: FuseAuditResult | undefined;
  let asar: AsarAuditResult | undefined;
  let signedEntitlements: SignedEntitlementsAuditResult | undefined;
  let helperRuntimes: HelperRuntimeAuditResult | undefined;

  if (options.appPath !== undefined) {
    const resolvedApp = resolve(options.appPath);
    const wire = await readElectronFuseWire(resolvedApp);
    fuses = verifyFuseWireStates(wire, {
      ...(options.allowDevInspect !== undefined ? { allowDevInspect: options.allowDevInspect } : {}),
      ...(options.expectRunAsNode !== undefined ? { expectRunAsNode: options.expectRunAsNode } : {}),
    });
    allIssues.push(...fuses.issues);

    const isAppBundle = resolvedApp.endsWith(".app") && existsSync(resolvedApp) && statSync(resolvedApp).isDirectory();
    if (isAppBundle) {
      asar = verifyAsarBundleIntegrity(resolvedApp);
      allIssues.push(...asar.issues);
      helperRuntimes = verifyHelperRuntimes(join(resolvedApp, "Contents", "Resources"), wire[FuseV1Options.RunAsNode], "darwin");
      allIssues.push(...helperRuntimes.issues);
      if (process.platform === "darwin" && options.skipCodesign !== true) {
        signedEntitlements = verifySignedAppEntitlements(resolvedApp);
        allIssues.push(...signedEntitlements.issues);
      }
    }
  }

  return {
    ok: allIssues.length === 0,
    entitlements,
    ...(fuses !== undefined ? { fuses } : {}),
    ...(asar !== undefined ? { asar } : {}),
    ...(signedEntitlements !== undefined ? { signedEntitlements } : {}),
    ...(helperRuntimes !== undefined ? { helperRuntimes } : {}),
    issues: allIssues,
  };
}

export function formatVerificationReport(report: FullVerificationReport): string {
  const lines: string[] = [];
  lines.push("GOAT 2 Electron Fuses & macOS Entitlements Verification");
  lines.push("");
  lines.push(
    `5-plist Minimal macOS Entitlements: ${report.entitlements.ok ? "PASS" : "FAIL"} ` +
      `(disable-library-validation: ${report.entitlements.disableLibraryValidationCount}/${report.entitlements.requiredPlistCount} = ${report.entitlements.disableLibraryValidationPercent}%)`,
  );
  for (const entry of report.entitlements.plists) {
    const badge = entry.issues.length === 0 ? "PASS" : "FAIL";
    const keysText = entry.trueKeys.length === 0 ? "(empty)" : entry.trueKeys.join(", ");
    lines.push(`  [${badge}] ${entry.role.padEnd(8)} ${entry.filename.padEnd(32)} ${keysText}`);
  }

  if (report.fuses !== undefined) {
    lines.push("");
    lines.push(`Electron Fuses (${ELECTRON_FUSE_SPECS.length} managed): ${report.fuses.ok ? "PASS" : "FAIL"}`);
    for (const check of report.fuses.checks) {
      const badge = check.ok ? "PASS" : "FAIL";
      lines.push(
        `  [${badge}] ${check.name.padEnd(38)} actual=${check.actual.padEnd(7)} expected=${check.expected}`,
      );
    }
  } else {
    lines.push("");
    lines.push("Electron Fuse Policy Matrix (pass --app <path> to verify a packaged binary):");
    for (const item of expectedElectronFuseStates({ allowDevInspect: false, runAsNode: false })) {
      lines.push(
        `  [SPEC] ${item.spec.name.padEnd(38)} ${formatFuseState(item.expectedState).padEnd(7)}  ${item.spec.rationale}`,
      );
    }
  }

  if (report.asar !== undefined) {
    lines.push("");
    lines.push(
      `ASAR Integrity: ${report.asar.ok ? "PASS" : "FAIL"} ` +
        `(SHA256=${report.asar.actualHeaderHash ?? "none"})`,
    );
  }

  if (report.signedEntitlements !== undefined) {
    lines.push("");
    lines.push(
      `Signed Bundle Entitlements: ${report.signedEntitlements.ok ? "PASS" : "FAIL"} ` +
        `(disable-library-validation: ${report.signedEntitlements.disableLibraryValidationCount}/${report.signedEntitlements.entries.length})`,
    );
  }

  if (report.helperRuntimes !== undefined) {
    const runtimes = report.helperRuntimes;
    lines.push("");
    lines.push(
      `Node Helper Runtimes: ${runtimes.ok ? "PASS" : "FAIL"} ` +
        `(helpers: ${runtimes.helpers.join(", ") || "none"}; shipped Node: ${runtimes.shippedNode ? "yes" : "no"})`,
    );
  }

  if (report.issues.length > 0) {
    lines.push("");
    lines.push("Failures:");
    for (const issue of report.issues) {
      lines.push(`  - ${issue}`);
    }
  }
  return lines.join("\n");
}

function parseCliArgs(argv: readonly string[]): {
  readonly options: VerifyElectronFusesOptions;
  readonly json: boolean;
} {
  let appPath: string | undefined;
  let entitlementsDir: string | undefined;
  let allowDevInspect = false;
  let expectRunAsNode: RunAsNodeExpectation = "disabled";
  let skipCodesign = false;
  let json = false;

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--app") {
      const value = argv[i + 1];
      if (value === undefined) throw new Error("--app requires a path");
      appPath = value;
      i += 1;
    } else if (arg === "--entitlements-dir") {
      const value = argv[i + 1];
      if (value === undefined) throw new Error("--entitlements-dir requires a directory");
      entitlementsDir = value;
      i += 1;
    } else if (arg === "--allow-dev-inspect") {
      allowDevInspect = true;
    } else if (arg === "--skip-codesign") {
      skipCodesign = true;
    } else if (arg === "--json") {
      json = true;
    } else if (arg !== undefined && arg.startsWith("--expect-run-as-node=")) {
      const mode = arg.slice("--expect-run-as-node=".length);
      if (mode !== "enabled" && mode !== "disabled" && mode !== "any") {
        throw new Error(`--expect-run-as-node must be enabled, disabled, or any (got ${mode})`);
      }
      expectRunAsNode = mode;
    } else {
      throw new Error(`unknown argument: ${String(arg)}`);
    }
  }

  return {
    json,
    options: {
      ...(appPath !== undefined ? { appPath } : {}),
      ...(entitlementsDir !== undefined ? { entitlementsDir } : {}),
      allowDevInspect,
      expectRunAsNode,
      skipCodesign,
    },
  };
}

function isMainModule(): boolean {
  const entry = process.argv[1];
  return entry !== undefined && resolve(entry) === fileURLToPath(import.meta.url);
}

if (isMainModule()) {
  let parsed: { readonly options: VerifyElectronFusesOptions; readonly json: boolean };
  try {
    parsed = parseCliArgs(process.argv.slice(2));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exit(2);
  }
  const report = await verifyElectronFusesAndEntitlements(parsed.options);
  console.log(parsed.json ? JSON.stringify(report, null, 2) : formatVerificationReport(report));
  process.exit(report.ok ? 0 : 1);
}
