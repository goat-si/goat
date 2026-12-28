#!/usr/bin/env node
// The Office viewer packs: engine WebAssembly and CJK fonts that the app downloads the first time a person opens such a
// document. apps/web/office-packs.lock.json pins every file by the SHA-256 of its unpacked bytes and is built into the
// signed app, so where a file came from never decides whether it is used.
//
//   node scripts/release/office-packs.ts lock            rewrite the lock from the installed packages
//   node scripts/release/office-packs.ts check           fail when the lock and the installed packages differ
//   node scripts/release/office-packs.ts assets <dir>    write each pack's release files to <dir>/<release tag>/
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { gunzipSync, gzipSync } from "node:zlib";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
export const OFFICE_PACK_LOCK_PATH = join(repoRoot, "apps/web/office-packs.lock.json");

/**
 * Pack releases share goat-si/goat2-releases with the app. Their tags never start with "goat2-", so no release listing,
 * feed or installer that looks for goat2-v<version> can pick one up. They are published as prereleases, which GitHub never
 * serves from releases/latest.
 */
export const OFFICE_PACK_TAG_PREFIX = "office-pack-";

export type OfficePackEncoding = "gzip" | "identity";

export interface OfficePackFile {
  readonly package: string;
  readonly path: string;
  /** SHA-256 of the unpacked file. */
  readonly sha256: string;
  readonly bytes: number;
  /** What a person downloads. Shown as the size and used for progress; the hash above is what is trusted. */
  readonly downloadBytes: number;
  readonly encoding: OfficePackEncoding;
}

export interface OfficePackLock {
  readonly schema: 1;
  readonly packs: Readonly<Record<string, { readonly files: readonly string[] }>>;
  readonly files: Readonly<Record<string, OfficePackFile>>;
}

interface Source {
  readonly package: string;
  readonly path: string;
}

const cjk = (face: string): Source => ({ package: "@betteroffice/fonts-cjk", path: `assets/${face}.otf.zst` });

const PACK_SOURCES: Readonly<Record<string, readonly Source[]>> = {
  office: [
    { package: "@betteroffice/docx", path: "dist/generated/edit/docx_edit_bg.wasm" },
    { package: "@betteroffice/docx", path: "dist/generated/parse/docx_parse_bg.wasm" },
    { package: "@betteroffice/docx", path: "dist/generated/opc/ooxml_opc_bg.wasm" },
    { package: "@betteroffice/xlsx", path: "dist/generated/xlsx_wasm_bg.wasm" },
    { package: "@betteroffice/pptx", path: "dist/generated/pptx_wasm_bg.wasm" },
    cjk("NotoSansJP-Regular"),
    cjk("NotoSansKR-Regular"),
    cjk("NotoSansSC-Regular"),
    cjk("NotoSansTC-Regular"),
    cjk("NotoSerifSC-Regular"),
  ],
  // A person who opens only .hwp and .hwpx files never downloads the engines above.
  hangul: [
    { package: "@rhwp/core", path: "rhwp_bg.wasm" },
    { package: "@expo-google-fonts/nanum-myeongjo", path: "400Regular/NanumMyeongjo_400Regular.ttf" },
    cjk("NotoSansKR-Regular"),
  ],
};

const fileName = (source: Source): string => source.path.slice(source.path.lastIndexOf("/") + 1);
const sha256 = (bytes: Uint8Array): string => createHash("sha256").update(bytes).digest("hex");

export function officePackSourcePath(file: Source, webRoot = join(repoRoot, "apps/web")): string {
  return join(webRoot, "node_modules", file.package, file.path);
}

/** Fonts arrive already compressed with zstd, so gzip would only add bytes. */
function encode(bytes: Uint8Array, encoding: OfficePackEncoding): Uint8Array {
  return encoding === "gzip" ? gzipSync(bytes, { level: 9 }) : bytes;
}

export function buildOfficePackLock(webRoot?: string): OfficePackLock {
  const files: Record<string, OfficePackFile> = {};
  const packs: Record<string, { files: string[] }> = {};
  for (const [pack, sources] of Object.entries(PACK_SOURCES)) {
    packs[pack] = { files: sources.map(fileName) };
    for (const source of sources) {
      const bytes = readFileSync(officePackSourcePath(source, webRoot));
      const encoding: OfficePackEncoding = source.path.endsWith(".zst") ? "identity" : "gzip";
      files[fileName(source)] = {
        ...source,
        sha256: sha256(bytes),
        bytes: bytes.length,
        downloadBytes: encode(bytes, encoding).length,
        encoding,
      };
    }
  }
  return { schema: 1, packs, files };
}

export function readOfficePackLock(path = OFFICE_PACK_LOCK_PATH): OfficePackLock {
  const lock = JSON.parse(readFileSync(path, "utf8")) as OfficePackLock;
  if (lock.schema !== 1) throw new Error(`Unsupported office pack lock schema: ${String(lock.schema)}`);
  return lock;
}

function packFiles(lock: OfficePackLock, pack: string): OfficePackFile[] {
  const names = lock.packs[pack]?.files;
  if (names === undefined) throw new Error(`Unknown office pack: ${pack}`);
  return names.map((name) => {
    const file = lock.files[name];
    if (file === undefined) throw new Error(`Office pack ${pack} names ${name}, which the lock does not describe`);
    return file;
  });
}

/** The name a file is published and requested under: its content, never its place in a package. */
export function officePackAssetName(file: Pick<OfficePackFile, "sha256" | "encoding">): string {
  return `${file.sha256}.${file.encoding === "gzip" ? "gz" : "bin"}`;
}

/** The tag follows the pack's contents, so it changes only when an engine or a font does. */
export function officePackTag(lock: OfficePackLock, pack: string): string {
  const names = packFiles(lock, pack).map(officePackAssetName).sort();
  return `${OFFICE_PACK_TAG_PREFIX}${pack}-${sha256(Buffer.from(names.join("\n"), "utf8")).slice(0, 16)}`;
}

/** Differences between the lock and the installed packages, one line each. Compressed sizes may vary with zlib. */
export function officePackLockDrift(lock: OfficePackLock, installed: OfficePackLock): string[] {
  const drift: string[] = [];
  if (JSON.stringify(lock.packs) !== JSON.stringify(installed.packs)) drift.push("the packs list different files");
  for (const name of new Set([...Object.keys(lock.files), ...Object.keys(installed.files)])) {
    const [pinned, found] = [lock.files[name], installed.files[name]];
    if (pinned?.sha256 !== found?.sha256 || pinned?.bytes !== found?.bytes || pinned?.encoding !== found?.encoding) {
      drift.push(`${name}: lock ${pinned?.sha256 ?? "missing"}, installed ${found?.sha256 ?? "missing"}`);
    }
  }
  return drift;
}

/** One file as it is published, checked against the lock before and after compression. */
export function packOfficePackFile(file: OfficePackFile, webRoot?: string): Uint8Array {
  const bytes = readFileSync(officePackSourcePath(file, webRoot));
  if (sha256(bytes) !== file.sha256) throw new Error(`${file.package}/${file.path} does not match the office pack lock`);
  const encoded = encode(bytes, file.encoding);
  if (file.encoding === "gzip" && sha256(gunzipSync(encoded)) !== file.sha256) throw new Error(`${file.path} did not survive compression`);
  return encoded;
}

/** Writes one pack's files as they are published. */
export function writeOfficePackAssets(lock: OfficePackLock, pack: string, outDir: string, webRoot?: string): string[] {
  mkdirSync(outDir, { recursive: true });
  return packFiles(lock, pack).map((file) => {
    const name = officePackAssetName(file);
    writeFileSync(join(outDir, name), packOfficePackFile(file, webRoot));
    return name;
  });
}

function main(args: readonly string[]): void {
  const [command, dir] = args;
  if (command === "lock") {
    writeFileSync(OFFICE_PACK_LOCK_PATH, JSON.stringify(buildOfficePackLock(), null, 2) + "\n");
    process.stdout.write("Wrote apps/web/office-packs.lock.json\n");
    return;
  }
  const lock = readOfficePackLock();
  const drift = officePackLockDrift(lock, buildOfficePackLock());
  if (drift.length > 0) {
    throw new Error(`apps/web/office-packs.lock.json is out of date. Run: node scripts/release/office-packs.ts lock\n${drift.join("\n")}`);
  }
  if (command === "check") {
    process.stdout.write("The office pack lock matches the installed packages.\n");
    return;
  }
  if (command === "assets" && dir !== undefined) {
    for (const pack of Object.keys(lock.packs)) {
      const tag = officePackTag(lock, pack);
      const names = writeOfficePackAssets(lock, pack, join(resolve(dir), tag));
      process.stdout.write(`${tag}: ${names.length} files\n`);
    }
    return;
  }
  throw new Error("Usage: office-packs.ts lock | check | assets <dir>");
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
    process.exitCode = 1;
  }
}
