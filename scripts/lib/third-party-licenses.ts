// @effect-diagnostics nodeBuiltinImport:off globalFetch:off - Vite's build plugin runs before an Effect runtime exists.

import * as NodeFSP from "node:fs/promises";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";
import * as NodeModule from "node:module";

import type { Plugin } from "vite-plus";

import {
  asPath,
  isRecord,
  readOptionalString,
  readConfig,
  generatedNoticeText,
  type PackageNoticeOverrideConfigEntry,
  type ThirdPartyLicensesConfig,
} from "./third-party-licenses-config.ts";
export { syncThirdPartyLicenseNotices } from "./third-party-licenses-config.ts";

export const THIRD_PARTY_LICENSES_FILE_NAME = "third-party-licenses.json";

export interface ThirdPartyLicenseEntry {
  readonly bundles: ReadonlyArray<string>;
  readonly kind: "custom" | "package";
  readonly license: string;
  readonly name: string;
  readonly noticeText: string;
  readonly sourceUrl: string | null;
  readonly version: string | null;
}

export interface ThirdPartyLicenseManifest {
  readonly schemaVersion: 1;
  readonly entries: ReadonlyArray<ThirdPartyLicenseEntry>;
}

export interface ThirdPartyLicensePackageManifest {
  readonly bundle: string;
  readonly path: string | URL;
}

export interface ThirdPartyLicensesPluginOptions {
  readonly configFile?: string | URL;
  readonly packageManifests: ReadonlyArray<ThirdPartyLicensePackageManifest>;
  readonly bundleName: string;
  /** GOAT 2 web (lane P6-A): where a notice file the config names (a v1 path) lives in this checkout. */
  readonly noticeFilePath?: (configuredPath: string) => string;
}

interface PackageJson {
  readonly bin?: unknown;
  readonly browser?: unknown;
  readonly dependencies?: Readonly<Record<string, string>>;
  readonly exports?: unknown;
  readonly homepage?: unknown;
  readonly license?: unknown;
  readonly licenses?: unknown;
  readonly main?: unknown;
  readonly module?: unknown;
  readonly name?: unknown;
  readonly optionalDependencies?: Readonly<Record<string, string>>;
  readonly "react-native"?: unknown;
  readonly repository?: unknown;
  readonly sass?: unknown;
  readonly style?: unknown;
  readonly types?: unknown;
  readonly typings?: unknown;
  readonly version?: unknown;
}

interface CollectedPackage {
  readonly bundles: Set<string>;
  readonly packageJson: PackageJson;
  readonly packageRoot: string;
}

interface PackageCollection {
  readonly byIdentity: Map<string, CollectedPackage>;
}

const NOTICE_FILE_PATTERN = /^(?:licen[cs]e|copying|notice)(?:[._-].*)?$/i;
const NOTICE_TEXT_EXTENSIONS = new Set([
  "",
  ".0bsd",
  ".agpl",
  ".apache2",
  ".bsd",
  ".gpl",
  ".isc",
  ".lgpl",
  ".markdown",
  ".md",
  ".mit",
  ".mpl",
  ".mpl2",
  ".rst",
  ".txt",
  ".unlicense",
]);
// GOAT 1 workspace packages are @goat/*, GOAT 2 ones @goat2/*.
const FIRST_PARTY_PACKAGE_PREFIXES = ["@goat/", "@goat2/"] as const;
const isFirstPartyPackage = (name: string) => FIRST_PARTY_PACKAGE_PREFIXES.some((prefix) => name.startsWith(prefix));

function isNoticeTextFile(fileName: string): boolean {
  return (
    NOTICE_FILE_PATTERN.test(fileName) &&
    NOTICE_TEXT_EXTENSIONS.has(NodePath.extname(fileName).toLowerCase())
  );
}

async function readPackageJson(packageJsonPath: string): Promise<PackageJson> {
  const source = await NodeFSP.readFile(packageJsonPath, "utf8");
  const value = JSON.parse(source) as unknown;
  if (!isRecord(value)) throw new Error(`Package manifest is not an object: ${packageJsonPath}`);
  return value as PackageJson;
}

function packageIdentity(packageJson: PackageJson, packageRoot: string): string {
  const name =
    typeof packageJson.name === "string" ? packageJson.name : NodePath.basename(packageRoot);
  const version = typeof packageJson.version === "string" ? packageJson.version : "unknown";
  return `${name}@${version}`;
}

async function findPackageRoot(
  resolvedPath: string,
  expectedName?: string,
): Promise<{ readonly packageJson: PackageJson; readonly packageRoot: string } | null> {
  let current = NodePath.dirname(resolvedPath);
  const root = NodePath.parse(current).root;

  while (current !== root) {
    const packageJsonPath = NodePath.join(current, "package.json");
    try {
      const packageJson = await readPackageJson(packageJsonPath);
      const matchesExpectedPackage =
        expectedName !== undefined
          ? packageJson.name === expectedName
          : typeof packageJson.name === "string" && typeof packageJson.version === "string";
      if (matchesExpectedPackage) {
        return { packageJson, packageRoot: await NodeFSP.realpath(current) };
      }
    } catch (error) {
      const code = isRecord(error) && typeof error.code === "string" ? error.code : null;
      if (code !== "ENOENT" && code !== "ENOTDIR") throw error;
    }
    current = NodePath.dirname(current);
  }
  return null;
}

async function resolveDependencyPackage(
  dependencyName: string,
  fromPackageJsonPath: string,
): Promise<{ readonly packageJson: PackageJson; readonly packageRoot: string } | null> {
  const requireFromPackage = NodeModule.createRequire(fromPackageJsonPath);
  const candidates = [`${dependencyName}/package.json`, dependencyName];
  for (const candidate of candidates) {
    try {
      const resolved = requireFromPackage.resolve(candidate);
      const found = await findPackageRoot(resolved, dependencyName);
      if (found) return found;
    } catch (error) {
      const code = isRecord(error) && typeof error.code === "string" ? error.code : null;
      if (code !== "MODULE_NOT_FOUND" && code !== "ERR_PACKAGE_PATH_NOT_EXPORTED") throw error;
    }
  }

  let current = NodePath.dirname(fromPackageJsonPath);
  const root = NodePath.parse(current).root;
  while (true) {
    const packageRoot = NodePath.join(current, "node_modules", dependencyName);
    try {
      const packageJson = await readPackageJson(NodePath.join(packageRoot, "package.json"));
      if (packageJson.name === dependencyName) {
        return { packageJson, packageRoot: await NodeFSP.realpath(packageRoot) };
      }
    } catch (error) {
      const code = isRecord(error) && typeof error.code === "string" ? error.code : null;
      if (code !== "ENOENT" && code !== "ENOTDIR") throw error;
    }
    if (current === root) break;
    current = NodePath.dirname(current);
  }
  return null;
}

function dependencyNames(packageJson: PackageJson): ReadonlyArray<string> {
  return [
    ...new Set([
      ...Object.keys(packageJson.dependencies ?? {}),
      ...Object.keys(packageJson.optionalDependencies ?? {}),
    ]),
  ].sort((left, right) => left.localeCompare(right));
}

interface ExportTarget {
  readonly path: string;
  readonly underTypesCondition: boolean;
}

function exportTargets(value: unknown, underTypesCondition = false): ReadonlyArray<ExportTarget> {
  if (typeof value === "string") return [{ path: value, underTypesCondition }];
  if (Array.isArray(value))
    return value.flatMap((item) => exportTargets(item, underTypesCondition));
  if (value === null || typeof value !== "object") return [];
  return Object.entries(value).flatMap(([key, item]) =>
    exportTargets(item, underTypesCondition || key.startsWith("types") || key === "typings"),
  );
}

function isTypeDeclaration(target: ExportTarget): boolean {
  return (
    target.underTypesCondition ||
    /\.d\.[cm]?ts$/u.test(target.path) ||
    target.path === "./package.json"
  );
}

function isDeclared(value: unknown): boolean {
  if (typeof value === "string") return value.trim() !== "";
  return value !== null && typeof value === "object" && Object.keys(value).length > 0;
}

async function fileExists(path: string): Promise<boolean> {
  try {
    await NodeFSP.access(path);
    return true;
  } catch {
    return false;
  }
}

/** Type declarations plus no JS entry mean nothing ships; a types name/condition alone does not prove that. */
async function isTypeOnlyPackage(packageJson: PackageJson, packageRoot: string): Promise<boolean> {
  const targets = exportTargets(packageJson.exports);
  const declaresTypes =
    isDeclared(packageJson.types) ||
    isDeclared(packageJson.typings) ||
    targets.some(isTypeDeclaration);
  if (!declaresTypes) return false;
  const entries = [
    packageJson.main,
    packageJson.module,
    packageJson.browser,
    packageJson["react-native"],
    packageJson.bin,
    packageJson.style,
    packageJson.sass,
  ];
  if (entries.some(isDeclared) || targets.some((target) => !isTypeDeclaration(target))) {
    return false;
  }
  // Without `exports`, Node still loads the package's index file, an empty `main` included.
  if (packageJson.exports !== undefined && packageJson.exports !== null) return true;
  for (const indexFile of ["index.js", "index.json", "index.node"]) {
    if (await fileExists(NodePath.join(packageRoot, indexFile))) return false;
  }
  return true;
}

async function collectProductionDependencyPackages(
  packageManifests: ReadonlyArray<ThirdPartyLicensePackageManifest>,
): Promise<PackageCollection> {
  const collection: PackageCollection = {
    byIdentity: new Map(),
  };
  const visited = new Set<string>();

  const visitManifest = async (packageJsonPath: string, bundle: string): Promise<void> => {
    const packageJson = await readPackageJson(packageJsonPath);
    for (const dependencyName of dependencyNames(packageJson)) {
      const resolved = await resolveDependencyPackage(dependencyName, packageJsonPath);
      if (!resolved) continue;
      const visitKey = `${bundle}:${resolved.packageRoot}`;
      if (visited.has(visitKey)) continue;
      visited.add(visitKey);

      const dependencyPackageJsonPath = NodePath.join(resolved.packageRoot, "package.json");
      const name =
        typeof resolved.packageJson.name === "string" ? resolved.packageJson.name : dependencyName;
      // Type-only packages ship nothing, but what they depend on may, so the walk goes on below.
      if (
        !isFirstPartyPackage(name) &&
        !(await isTypeOnlyPackage(resolved.packageJson, resolved.packageRoot))
      ) {
        const identity = packageIdentity(resolved.packageJson, resolved.packageRoot);
        const existing = collection.byIdentity.get(identity);
        if (existing) {
          existing.bundles.add(bundle);
        } else {
          collection.byIdentity.set(identity, {
            bundles: new Set([bundle]),
            packageJson: resolved.packageJson,
            packageRoot: resolved.packageRoot,
          });
        }
      }

      await visitManifest(dependencyPackageJsonPath, bundle);
    }
  };

  for (const manifest of packageManifests) {
    await visitManifest(asPath(manifest.path), manifest.bundle);
  }
  return collection;
}

function moduleFilePath(moduleId: string): string | null {
  if (moduleId.startsWith("\0") || moduleId.includes("\0")) return null;
  const withoutQuery = moduleId.split(/[?#]/, 1)[0] ?? moduleId;
  const viteFilePath = withoutQuery.startsWith("/@fs/")
    ? withoutQuery.slice("/@fs/".length)
    : withoutQuery;
  const filePath = withoutQuery.startsWith("file:")
    ? NodeURL.fileURLToPath(withoutQuery)
    : /^[A-Za-z]:[\\/]/.test(viteFilePath)
      ? viteFilePath
      : NodePath.resolve("/", viteFilePath);
  const normalized = filePath.replaceAll("\\", "/");
  return normalized.includes("/node_modules/") ? filePath : null;
}

async function addBundledModulePackages(
  collection: PackageCollection,
  moduleIds: ReadonlyArray<string>,
  bundle: string,
): Promise<void> {
  for (const moduleId of moduleIds) {
    const filePath = moduleFilePath(moduleId);
    if (!filePath) continue;
    let found: Awaited<ReturnType<typeof findPackageRoot>>;
    try {
      found = await findPackageRoot(await NodeFSP.realpath(filePath));
    } catch (error) {
      const code = isRecord(error) && typeof error.code === "string" ? error.code : null;
      if (code === "ENOENT" || code === "ENOTDIR") continue;
      throw error;
    }
    if (!found || typeof found.packageJson.name !== "string") continue;
    if (isFirstPartyPackage(found.packageJson.name)) continue;
    const identity = packageIdentity(found.packageJson, found.packageRoot);
    const existing = collection.byIdentity.get(identity);
    if (existing) {
      existing.bundles.add(bundle);
    } else {
      collection.byIdentity.set(identity, {
        bundles: new Set([bundle]),
        packageJson: found.packageJson,
        packageRoot: found.packageRoot,
      });
    }
  }
}

function normalizeLicense(packageJson: PackageJson): string | null {
  if (typeof packageJson.license === "string" && packageJson.license.trim().length > 0) {
    return packageJson.license.trim();
  }
  if (isRecord(packageJson.license) && typeof packageJson.license.type === "string") {
    return packageJson.license.type.trim() || null;
  }
  const declaredLicenses = Array.isArray(packageJson.license)
    ? packageJson.license
    : packageJson.licenses;
  if (Array.isArray(declaredLicenses)) {
    const licenses = declaredLicenses
      .map((entry) => {
        if (typeof entry === "string") return entry.trim();
        if (isRecord(entry) && typeof entry.type === "string") return entry.type.trim();
        return "";
      })
      .filter((entry) => entry.length > 0);
    if (licenses.length > 0) return licenses.join(" OR ");
  }
  return null;
}

function normalizeRepositoryUrl(value: unknown): string | null {
  const raw =
    typeof value === "string"
      ? value
      : isRecord(value) && typeof value.url === "string"
        ? value.url
        : null;
  if (!raw) return null;
  const trimmed = raw.trim();
  if (trimmed.startsWith("github:")) return `https://github.com/${trimmed.slice(7)}`;
  const normalized = trimmed
    .replace(/^git\+ssh:\/\/git@github\.com\//, "https://github.com/")
    .replace(/^git\+/, "")
    .replace(/^git@github\.com:/, "https://github.com/")
    .replace(/^ssh:\/\/(?:git@)?github\.com\//, "https://github.com/")
    .replace(/^git:\/\/github\.com\//, "https://github.com/")
    .replace(/#.*$/, "")
    .replace(/\.git$/, "");
  if (/^[\w.-]+\/[\w.-]+$/.test(normalized)) return `https://github.com/${normalized}`;
  return normalized;
}

function packageSourceUrl(packageJson: PackageJson): string | null {
  if (typeof packageJson.homepage === "string" && packageJson.homepage.trim().length > 0) {
    return packageJson.homepage.trim();
  }
  return normalizeRepositoryUrl(packageJson.repository);
}

async function readPackageNoticeText(packageRoot: string): Promise<string | null> {
  const noticeFiles: string[] = [];
  const rootEntries = await NodeFSP.readdir(packageRoot, { withFileTypes: true });
  noticeFiles.push(
    ...rootEntries
      .filter((entry) => entry.isFile() && isNoticeTextFile(entry.name))
      .map((entry) => entry.name),
  );

  const collectNestedNoticeFiles = async (directory: string, depth: number): Promise<void> => {
    // In a LICENSES folder every text file is a notice, whatever its name (OFL-Inter.txt, MIT-wuff.txt).
    const isLicenseFolder = /^licen[cs]es$/i.test(NodePath.basename(directory));
    const directoryEntries = await NodeFSP.readdir(NodePath.join(packageRoot, directory), {
      withFileTypes: true,
    });
    await Promise.all(
      directoryEntries.map(async (entry) => {
        const relativePath = NodePath.join(directory, entry.name);
        if (entry.isFile() && (isNoticeTextFile(entry.name) || (isLicenseFolder && /\.(?:txt|md)$/i.test(entry.name)))) {
          noticeFiles.push(relativePath);
          return;
        }
        if (
          depth > 0 &&
          entry.isDirectory() &&
          entry.name !== "node_modules" &&
          entry.name !== ".git"
        ) {
          await collectNestedNoticeFiles(relativePath, depth - 1);
        }
      }),
    );
  };
  await Promise.all(
    rootEntries
      .filter(
        (entry) => entry.isDirectory() && entry.name !== "node_modules" && entry.name !== ".git",
      )
      .map((entry) => collectNestedNoticeFiles(entry.name, 2)),
  );
  noticeFiles.sort((left, right) => left.localeCompare(right));
  if (noticeFiles.length === 0) return null;

  const sections: string[] = [];
  for (const fileName of noticeFiles) {
    const contents = (await NodeFSP.readFile(NodePath.join(packageRoot, fileName), "utf8")).trim();
    if (contents.length === 0) continue;
    sections.push(noticeFiles.length === 1 ? contents : `${fileName}\n\n${contents}`);
  }
  return sections.length > 0 ? sections.join("\n\n---\n\n") : null;
}

function repositoryNoticeKey(packageJson: PackageJson, license: string): string | null {
  const repositoryUrl = normalizeRepositoryUrl(packageJson.repository);
  return repositoryUrl ? `${repositoryUrl.toLowerCase()}\n${license.toLowerCase()}` : null;
}

async function collectRepositoryNotices(
  collection: PackageCollection,
  packageNotices: Map<string, Promise<string | null>>,
): Promise<ReadonlyMap<string, string>> {
  const notices = new Map<string, string>();
  const candidates = await Promise.all(
    [...collection.byIdentity.values()].map(async (collected) => {
      const license = normalizeLicense(collected.packageJson);
      if (!license) return null;
      const key = repositoryNoticeKey(collected.packageJson, license);
      if (!key) return null;
      const noticeText = await packageNoticeText(collected.packageRoot, packageNotices);
      return noticeText ? { key, noticeText } : null;
    }),
  );
  for (const candidate of candidates) {
    if (candidate && !notices.has(candidate.key)) notices.set(candidate.key, candidate.noticeText);
  }
  return notices;
}

function packageNoticeText(
  packageRoot: string,
  cache: Map<string, Promise<string | null>>,
): Promise<string | null> {
  const existing = cache.get(packageRoot);
  if (existing) return existing;
  const notice = readPackageNoticeText(packageRoot);
  cache.set(packageRoot, notice);
  return notice;
}

function findPackageOverride(
  overrides: ReadonlyArray<PackageNoticeOverrideConfigEntry>,
  name: string,
  version: string,
  packageJson: PackageJson,
): PackageNoticeOverrideConfigEntry | undefined {
  const repositoryUrl = normalizeRepositoryUrl(packageJson.repository)?.toLowerCase();
  const matchesRepository = (override: PackageNoticeOverrideConfigEntry) =>
    repositoryUrl !== undefined &&
    override.repositoryUrl !== undefined &&
    normalizeRepositoryUrl(override.repositoryUrl)?.toLowerCase() === repositoryUrl;
  return (
    overrides.find((override) => override.name === name && override.version === version) ??
    overrides.find((override) => override.name === name && override.version === undefined) ??
    overrides.find((override) => matchesRepository(override) && override.version === version) ??
    overrides.find((override) => matchesRepository(override) && override.version === undefined)
  );
}

async function packageEntry(
  collected: CollectedPackage,
  config: ThirdPartyLicensesConfig,
  configDirectory: string,
  packageNotices: Map<string, Promise<string | null>>,
  repositoryNotices: ReadonlyMap<string, string>,
): Promise<ThirdPartyLicenseEntry> {
  const name =
    typeof collected.packageJson.name === "string"
      ? collected.packageJson.name
      : NodePath.basename(collected.packageRoot);
  const version =
    typeof collected.packageJson.version === "string" ? collected.packageJson.version : "unknown";
  const override = findPackageOverride(
    config.packageOverrides,
    name,
    version,
    collected.packageJson,
  );
  const license = override?.license ?? normalizeLicense(collected.packageJson);
  if (!license || /^(?:unlicensed|proprietary)$/i.test(license)) {
    throw new Error(
      `${name}@${version} does not declare a distributable license. Add a package override in the third-party license config if the package publishes its notice elsewhere.`,
    );
  }

  const repositoryKey = repositoryNoticeKey(collected.packageJson, license);
  const noticeText = override?.generatedNotices
    ? await generatedNoticeText(override.generatedNotices, configDirectory)
    : override?.noticeFile
      ? (
          await NodeFSP.readFile(NodePath.resolve(configDirectory, override.noticeFile), "utf8")
        ).trim()
      : ((await packageNoticeText(collected.packageRoot, packageNotices)) ??
        (repositoryKey ? repositoryNotices.get(repositoryKey) : undefined));
  if (!noticeText) {
    throw new Error(
      `${name}@${version} does not include a license or notice file. Add a package override with "noticeFile" or "generatedNotice" in the third-party license config.`,
    );
  }

  return {
    bundles: [...collected.bundles].sort((left, right) => left.localeCompare(right)),
    kind: "package",
    license,
    name,
    noticeText,
    sourceUrl: override?.sourceUrl ?? packageSourceUrl(collected.packageJson),
    version,
  };
}

function withNoticeFilePaths(
  config: ThirdPartyLicensesConfig,
  noticeFilePath: ((configuredPath: string) => string) | undefined,
): ThirdPartyLicensesConfig {
  if (!noticeFilePath) return config;
  return {
    customNotices: config.customNotices.map((notice) =>
      notice.noticeFiles ? { ...notice, noticeFiles: notice.noticeFiles.map(noticeFilePath) } : notice,
    ),
    packageOverrides: config.packageOverrides.map((override) =>
      override.noticeFile ? { ...override, noticeFile: noticeFilePath(override.noticeFile) } : override,
    ),
  };
}

async function customEntries(
  config: ThirdPartyLicensesConfig,
  configDirectory: string,
  includedBundles: ReadonlySet<string>,
): Promise<ReadonlyArray<ThirdPartyLicenseEntry>> {
  const deviceToolVersions: unknown = JSON.parse(
    await NodeFSP.readFile(
      new URL("../../apps/server/src/device/deviceToolVersions.json", import.meta.url),
      "utf8",
    ),
  );
  if (!isRecord(deviceToolVersions)) throw new Error("Device tool versions must be an object.");
  const entries = await Promise.all(
    config.customNotices
      .filter(
        (notice) =>
          (notice.includeInBundles ?? notice.bundles) === undefined ||
          (notice.includeInBundles ?? notice.bundles)?.some((bundle) =>
            includedBundles.has(bundle),
          ),
      )
      .map(async (notice) => {
        const generated = notice.generatedNotices;
        const files = notice.noticeFiles;
        const noticeText = generated
          ? await generatedNoticeText(generated, configDirectory)
          : files
            ? (
                await Promise.all(
                  files.map(async (noticeFile) => {
                    const contents = (
                      await NodeFSP.readFile(NodePath.resolve(configDirectory, noticeFile), "utf8")
                    ).trim();
                    if (contents.length === 0) {
                      throw new Error(`Custom third-party notice "${notice.name}" is empty.`);
                    }
                    return contents;
                  }),
                )
              ).join("\n\n---\n\n")
            : await Promise.reject(new TypeError("Cannot read properties of undefined (reading 'map')"));
        if (noticeText.length === 0) {
          throw new Error(`Custom third-party notice "${notice.name}" is empty.`);
        }
        return {
          bundles: [...(notice.bundles ?? ["assets"])].sort((left, right) =>
            left.localeCompare(right),
          ),
          kind: "custom" as const,
          license: notice.license,
          name: notice.name,
          noticeText,
          sourceUrl: notice.sourceUrl ?? null,
          version:
            readOptionalString(deviceToolVersions, notice.name, "Device tool versions") ??
            notice.version ??
            null,
        };
      }),
  );
  return entries;
}

function entrySort(left: ThirdPartyLicenseEntry, right: ThirdPartyLicenseEntry): number {
  return (
    left.name.localeCompare(right.name) ||
    (left.version ?? "").localeCompare(right.version ?? "") ||
    left.kind.localeCompare(right.kind)
  );
}

function assertUniqueEntries(entries: ReadonlyArray<ThirdPartyLicenseEntry>): void {
  const identities = new Set<string>();
  for (const entry of entries) {
    const identity = JSON.stringify([entry.kind, entry.name, entry.version]);
    if (identities.has(identity)) {
      throw new Error(
        `Third-party license generation found a duplicate ${entry.kind} notice for ${entry.name}${entry.version ? `@${entry.version}` : ""}.`,
      );
    }
    identities.add(identity);
  }
}

export async function generateThirdPartyLicenseManifest(input: {
  readonly configFile?: string | URL;
  readonly packageManifests: ReadonlyArray<ThirdPartyLicensePackageManifest>;
  readonly bundledModuleIds?: ReadonlyArray<string>;
  readonly bundleName?: string;
  readonly noticeFilePath?: (configuredPath: string) => string;
}): Promise<ThirdPartyLicenseManifest> {
  const [{ config: configured, directory }, collection] = await Promise.all([
    readConfig(input.configFile),
    collectProductionDependencyPackages(input.packageManifests),
  ]);
  const config = withNoticeFilePaths(configured, input.noticeFilePath);
  if (input.bundledModuleIds && input.bundleName) {
    await addBundledModulePackages(collection, input.bundledModuleIds, input.bundleName);
  }

  const packageNotices = new Map<string, Promise<string | null>>();
  const repositoryNotices = await collectRepositoryNotices(collection, packageNotices);

  const packageEntryResults = await Promise.allSettled(
    [...collection.byIdentity.values()].map((collected) =>
      packageEntry(collected, config, directory, packageNotices, repositoryNotices),
    ),
  );
  const failures = packageEntryResults.flatMap((result) =>
    result.status === "rejected"
      ? [result.reason instanceof Error ? result.reason.message : String(result.reason)]
      : [],
  );
  if (failures.length > 0) {
    throw new Error(
      `Third-party license generation found ${String(failures.length)} invalid package notice${failures.length === 1 ? "" : "s"}:\n${failures.map((failure) => `- ${failure}`).join("\n")}`,
    );
  }
  const packageEntries = packageEntryResults.flatMap((result) =>
    result.status === "fulfilled" ? [result.value] : [],
  );
  const includedBundles = new Set(input.packageManifests.map((manifest) => manifest.bundle));
  if (input.bundleName) includedBundles.add(input.bundleName);
  const manualEntries = await customEntries(config, directory, includedBundles);
  const entries = [...packageEntries, ...manualEntries].sort(entrySort);
  assertUniqueEntries(entries);
  return {
    schemaVersion: 1,
    entries,
  };
}

const NOTICES_INTRO = [
  "THIRD-PARTY NOTICES",
  "GOAT 2 includes the third-party software listed here, each under its own license. A license text that several packages share is printed once, below their names.",
  "Some parts bring their own notices beside them: Node.js (node/LICENSE), herdr-core (herdr-core/), the speech engine (speech-engine/licenses/) and Electron (LICENSES.chromium.html).",
].join("\n\n");
const NOTICES_RULE = "=".repeat(80);

/** THIRD-PARTY-NOTICES.txt: the same entries as plain text, in an order that depends on the entries alone. */
export function renderThirdPartyNotices(entries: ReadonlyArray<ThirdPartyLicenseEntry>): string {
  if (entries.length === 0) throw new Error("There are no third-party packages to list.");
  const packagesByText = new Map<string, Set<string>>();
  for (const entry of entries) {
    const text = entry.noticeText.replaceAll(/\r\n?/gu, "\n").replaceAll(/[ \t]+$/gmu, "").trim();
    const title = [entry.name, entry.version, `(${entry.license})`, entry.sourceUrl].filter(Boolean).join(" ");
    packagesByText.set(text, (packagesByText.get(text) ?? new Set()).add(title));
  }
  const byCodeUnit = (left: string, right: string) => (left < right ? -1 : left > right ? 1 : 0);
  const sections = [...packagesByText]
    .map(([text, titles]) => ({ text, titles: [...titles].sort(byCodeUnit).join("\n") }))
    .sort((left, right) => byCodeUnit(left.titles, right.titles));
  return `${[NOTICES_INTRO, ...sections.map(({ text, titles }) => `${titles}\n\n${text}`)].join(`\n\n${NOTICES_RULE}\n\n`)}\n`;
}

function moduleIdsFromBundle(bundle: unknown): ReadonlyArray<string> {
  const ids = new Set<string>();
  if (!isRecord(bundle)) return [];
  for (const output of Object.values(bundle)) {
    if (!isRecord(output) || output.type !== "chunk" || !isRecord(output.modules)) continue;
    for (const id of Object.keys(output.modules)) ids.add(id);
  }
  return [...ids];
}

function serializeManifest(manifest: ThirdPartyLicenseManifest): string {
  return `${JSON.stringify(manifest)}\n`;
}

export function thirdPartyLicensesPlugin(options: ThirdPartyLicensesPluginOptions): Plugin {
  return {
    name: "goat:third-party-licenses",
    configureServer(server) {
      let manifestPromise: Promise<ThirdPartyLicenseManifest> | null = null;
      server.middlewares.use((request, response, next) => {
        if (request.url?.split("?", 1)[0] !== `/${THIRD_PARTY_LICENSES_FILE_NAME}`) {
          next();
          return;
        }
        manifestPromise ??= generateThirdPartyLicenseManifest({
          packageManifests: options.packageManifests,
          bundleName: options.bundleName,
          ...(options.configFile !== undefined ? { configFile: options.configFile } : {}),
          ...(options.noticeFilePath !== undefined ? { noticeFilePath: options.noticeFilePath } : {}),
        }).catch((error: unknown) => {
          manifestPromise = null;
          throw error;
        });
        void manifestPromise.then(
          (manifest) => {
            response.statusCode = 200;
            response.setHeader("Content-Type", "application/json; charset=utf-8");
            response.setHeader("Cache-Control", "no-store");
            response.end(serializeManifest(manifest));
          },
          (error: unknown) => {
            next(error instanceof Error ? error : new Error(String(error)));
          },
        );
      });
    },
    async generateBundle(_outputOptions, bundle) {
      const manifest = await generateThirdPartyLicenseManifest({
        packageManifests: options.packageManifests,
        bundledModuleIds: moduleIdsFromBundle(bundle),
        bundleName: options.bundleName,
        ...(options.configFile !== undefined ? { configFile: options.configFile } : {}),
        ...(options.noticeFilePath !== undefined ? { noticeFilePath: options.noticeFilePath } : {}),
      });
      this.emitFile({
        type: "asset",
        fileName: THIRD_PARTY_LICENSES_FILE_NAME,
        source: serializeManifest(manifest),
      });
    },
  };
}
