// THIRD-PARTY-NOTICES.txt of a release: what the npm manifest (third-party-licenses.ts) does not know, the Rust crates and Go
// modules the shipped binaries link, and the file itself. scripts/release/third-party-notices.ts writes it.
import { execFile } from "node:child_process";
import { readdir, readFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import {
  generateThirdPartyLicenseManifest,
  renderThirdPartyNotices,
  type ThirdPartyLicenseEntry,
} from "./third-party-licenses.ts";
import { asPath, generatedNoticeText, isRecord, spdxTemplateIds } from "./third-party-licenses-config.ts";

export type NoticeCommand = (
  command: string,
  args: readonly string[],
  options?: { readonly cwd?: string; readonly env?: Readonly<Record<string, string>> },
) => Promise<string>;

/** The workspace packages whose binaries a release ships. */
export const SHIPPED_CARGO_PACKAGES = ["goat2-host", "goat2-acp-mcp-bridge", "goat2-aside-acp", "goat2-screen-cell", "goat2-sandbox", "goat2-pen-cli"] as const;
/** A release ships goat2-pen for each of these, and a module can be linked on one of them only. */
const GO_SYSTEMS = ["darwin", "linux", "windows"] as const;
const LICENSE_FILE = /^(?:licen[cs]es?|copying|copyright|notices?|unlicense|third[._ -]?party[._ -]?(?:notices?|licen[cs]es?))(?:[._-].*)?$/iu;
const LICENSE_FOLDER = /^licen[cs]es$/iu;
/** At the top of a package these accompany its license and do not replace it. */
const NOTICE_FILE = /^(?:notices?|third)/iu;
/** Files of these types are code that happens to be called license or notice. */
const CODE_FILE = /\.(?:c|cc|cpp|css|go|h|hpp|html?|js|json|lock|m|mjs|py|rs|sh|swift|toml|ts|ya?ml|zig)$/iu;
/** Folders of a source package that no binary is built from. */
const UNSHIPPED_FOLDER = /^(?:\..*|node_modules|target|tests?|testdata|benches|benchmarks?|examples?|fuzz)$/iu;
const MAX_OUTPUT_BYTES = 256 * 1024 * 1024;

const runCommand: NoticeCommand = (command, args, options) =>
  new Promise((done, fail) => {
    const env = options?.env ? { ...process.env, ...options.env } : process.env;
    execFile(command, [...args], { cwd: options?.cwd, env, maxBuffer: MAX_OUTPUT_BYTES, encoding: "utf8" }, (error, stdout, stderr) => {
      if (error) fail(new Error(`${command} ${args[0] ?? ""} failed: ${stderr.trim().slice(-2_000) || error.message}`));
      else done(stdout);
    });
  });

const joinTexts = (texts: readonly string[]): string => [...new Set(texts.filter((text) => text !== ""))].join("\n\n---\n\n");

/**
 * The license and notice texts of a source package: its own, at the top, and those of code it carries in its folders (a C
 * library behind a Rust wrapper, Unicode tables), which the package's own license does not speak for.
 */
async function sourceNotices(root: string): Promise<{ readonly own: string; readonly carried: readonly string[] }> {
  const read = async (path: string) => (await readFile(path, "utf8")).trim();
  const own: string[] = [];
  const carried: string[] = [];
  const walk = async (folder: string, into: string[], all: boolean): Promise<void> => {
    const items = (await readdir(folder, { withFileTypes: true })).sort((a, b) => (a.name < b.name ? -1 : 1));
    for (const item of items) {
      if (!item.isFile() || CODE_FILE.test(item.name) || !(all || LICENSE_FILE.test(item.name))) continue;
      (NOTICE_FILE.test(item.name) ? carried : into).push(await read(join(folder, item.name)));
    }
    for (const item of items) {
      if (item.isDirectory() && !UNSHIPPED_FOLDER.test(item.name)) await walk(join(folder, item.name), carried, LICENSE_FOLDER.test(item.name));
    }
  };
  await walk(root, own, false);
  return { own: joinTexts(own), carried };
}

/**
 * The licenses to print for an SPDX expression when the package ships no text: every side of AND, and for OR the first of MIT,
 * then any other this repository has a text for. null when that cannot satisfy the expression.
 */
export function chooseSpdxLicenses(expression: string, known: ReadonlySet<string>): readonly string[] | null {
  const tokens = expression.replaceAll("/", " OR ").match(/[()]|[^\s()]+/gu) ?? [];
  let at = 0;
  const atom = (): readonly string[] | null | undefined => {
    const token = tokens[at];
    at += 1;
    if (token === "(") {
      const inner = either();
      if (tokens[at] !== ")") return undefined;
      at += 1;
      return inner;
    }
    if (token === undefined || token === ")" || token === "OR" || token === "AND") return undefined;
    // An exception changes the license, and there is no text for the pair.
    if (tokens[at] === "WITH") {
      at += 2;
      return null;
    }
    return known.has(token) ? [token] : null;
  };
  const every = (): readonly string[] | null | undefined => {
    let all = atom();
    while (tokens[at] === "AND") {
      at += 1;
      const next = atom();
      if (next === undefined || all === undefined) return undefined;
      all = all === null || next === null ? null : [...all, ...next];
    }
    return all;
  };
  function either(): readonly string[] | null | undefined {
    const sides = [every()];
    while (tokens[at] === "OR") {
      at += 1;
      sides.push(every());
    }
    if (sides.includes(undefined)) return undefined;
    const usable = sides.filter((side) => side !== null && side !== undefined);
    return usable.find((side) => side.length === 1 && side[0] === "MIT") ?? usable[0] ?? null;
  }
  const chosen = either();
  return at === tokens.length ? (chosen ?? null) : null;
}

interface CargoPackage {
  readonly id: string;
  readonly name: string;
  readonly version: string;
  readonly source: string | null;
  readonly license: string | null;
  readonly license_file: string | null;
  readonly authors: readonly string[];
  readonly repository: string | null;
  readonly manifest_path: string;
}
interface CargoMetadata {
  readonly packages: readonly CargoPackage[];
  readonly resolve: {
    readonly nodes: ReadonlyArray<{ readonly id: string; readonly deps: ReadonlyArray<{ readonly pkg: string; readonly dep_kinds: ReadonlyArray<{ readonly kind: string | null }> }> }>;
  };
}

/** The declared license of a crate that has no license file at its top. */
async function declaredNotice(crate: CargoPackage, configDirectory: string, known: ReadonlySet<string>): Promise<string> {
  if (crate.license_file !== null) return (await readFile(resolve(dirname(crate.manifest_path), crate.license_file), "utf8")).trim();
  const licenses = chooseSpdxLicenses(crate.license ?? "", known);
  if (licenses === null || licenses.length === 0) {
    throw new Error(`${crate.name}@${crate.version} ships no license text, and ${crate.license ?? "its missing license"} has none in third-party-licenses/spdx.`);
  }
  const authors = crate.authors.map((author) => author.replace(/\s*<[^>]*>/gu, "").trim()).filter((author) => author !== "");
  const holders = authors.length > 0 ? authors.join(", ") : `the ${crate.name} authors`;
  return generatedNoticeText(licenses.map((licenseId) => ({ licenseId, copyrights: [`Copyright (c) ${holders}`] })), configDirectory);
}

async function crateNotice(crate: CargoPackage, configDirectory: string, known: ReadonlySet<string>): Promise<string> {
  const { own, carried } = await sourceNotices(dirname(crate.manifest_path));
  return joinTexts([own === "" ? await declaredNotice(crate, configDirectory, known) : own, ...carried]);
}

/** The registry crates the shipped binaries link on any platform (normal dependencies, reached through workspace crates too). */
export async function collectCargoNotices(input: {
  readonly configFile: string | URL;
  readonly repoRoot: string;
  readonly roots?: readonly string[];
  readonly run?: NoticeCommand;
}): Promise<readonly ThirdPartyLicenseEntry[]> {
  const args = ["metadata", "--locked", "--format-version", "1", "--features", "goat2-host/semantic-onnx-dynamic"];
  const metadata = JSON.parse(await (input.run ?? runCommand)("cargo", args, { cwd: input.repoRoot })) as CargoMetadata;
  const packages = new Map(metadata.packages.map((crate) => [crate.id, crate]));
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const queue = (input.roots ?? SHIPPED_CARGO_PACKAGES).map((name) => {
    const root = metadata.packages.find((crate) => crate.name === name && crate.source === null);
    if (root === undefined) throw new Error(`The shipped Cargo package ${name} is not in this workspace.`);
    return root.id;
  });
  const linked = new Set(queue);
  for (let id = queue.pop(); id !== undefined; id = queue.pop()) {
    for (const dep of nodes.get(id)?.deps ?? []) {
      if (linked.has(dep.pkg) || !dep.dep_kinds.some(({ kind }) => kind === null)) continue;
      linked.add(dep.pkg);
      queue.push(dep.pkg);
    }
  }
  const configDirectory = dirname(asPath(input.configFile));
  const known = await spdxTemplateIds(configDirectory);
  const crates = [...linked].flatMap((id) => packages.get(id) ?? []).filter((crate) => crate.source !== null);
  return Promise.all(
    crates.map(async (crate) => ({
      bundles: ["host"],
      kind: "package" as const,
      license: crate.license ?? "see text",
      name: crate.name,
      noticeText: await crateNotice(crate, configDirectory, known),
      sourceUrl: crate.repository,
      version: crate.version,
    })),
  );
}

interface GoModule {
  readonly Path: string;
  readonly Version?: string;
  readonly Main?: boolean;
  readonly Dir?: string;
}

/** go list -json prints one object after another, each closed by a brace in the first column. */
function parseGoList(output: string): readonly unknown[] {
  return output.split(/(?<=^\})\s*$/mu).filter((part) => part.trim() !== "").map((part) => JSON.parse(part) as unknown);
}

/** The modules goat2-pen links on any system a release ships it for. Go's own license is in third-party-licenses.config.json. */
export async function collectGoNotices(input: { readonly repoRoot: string; readonly run?: NoticeCommand }): Promise<readonly ThirdPartyLicenseEntry[]> {
  const modules = new Map<string, GoModule>();
  for (const system of GO_SYSTEMS) {
    const output = await (input.run ?? runCommand)("go", ["list", "-deps", "-mod=readonly", "-json=ImportPath,Standard,Module", "."], {
      cwd: join(input.repoRoot, "pen"),
      env: { GOOS: system, CGO_ENABLED: "0" },
    });
    for (const item of parseGoList(output)) {
      const linked = isRecord(item) ? (item["Module"] as GoModule | undefined) : undefined;
      if (linked !== undefined && linked.Main !== true) modules.set(linked.Path, linked);
    }
  }
  return Promise.all(
    [...modules.values()].sort((a, b) => (a.Path < b.Path ? -1 : 1)).map(async (linked) => {
      const { own, carried } = linked.Dir === undefined ? { own: "", carried: [] } : await sourceNotices(linked.Dir);
      if (own === "") throw new Error(`The Go module ${linked.Path} has no license text.`);
      const noticeText = joinTexts([own, ...carried]);
      return {
        bundles: ["host"], kind: "package" as const, license: "see text", name: linked.Path, noticeText,
        sourceUrl: `https://${linked.Path}`, version: linked.Version ?? null,
      };
    }),
  );
}

/** The whole file for this checkout. Needs installed npm packages, cargo and go; a package without a license fails it. */
export async function buildThirdPartyNotices(repoRoot: string): Promise<{ readonly text: string; readonly entries: number }> {
  const configFile = join(repoRoot, "third-party-licenses.config.json");
  const [npm, cargo, go] = await Promise.all([
    generateThirdPartyLicenseManifest({
      configFile,
      bundleName: "assets",
      packageManifests: ["web", "desktop"].map((bundle) => ({ bundle, path: join(repoRoot, "apps", bundle, "package.json") })),
    }),
    collectCargoNotices({ configFile, repoRoot }),
    collectGoNotices({ repoRoot }),
  ]);
  const entries = [...npm.entries, ...cargo, ...go];
  return { text: renderThirdPartyNotices(entries), entries: entries.length };
}
