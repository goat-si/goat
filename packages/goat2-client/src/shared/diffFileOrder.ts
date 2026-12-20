import { isJsWhitespace, NextCharIndex, type LinearScanMeter } from "./linearText.ts";

function required<T>(value: T | undefined): T {
  if (value === undefined) throw new Error("Missing diff ordering entry");
  return value;
}

interface OrderableDiffFile {
  readonly additionLines: ReadonlyArray<string>;
  readonly deletionLines: ReadonlyArray<string>;
}

type DiffFileTier = "source" | "test" | "generated";

const GENERATED_FILE_NAMES = new Set([
  "pnpm-lock.yaml",
  "yarn.lock",
  "package-lock.json",
  "bun.lockb",
  "Cargo.lock",
  "go.sum",
  "composer.lock",
  "Gemfile.lock",
]);
const GENERATED_DIRECTORIES = new Set([
  "__snapshots__",
  "__generated__",
  "dist",
  "build",
  "vendor",
]);
const TEST_DIRECTORIES = new Set(["__tests__", "tests", "test"]);
// `.mts` also ends in `.ts`, so longer extensions come first.
const MODULE_EXTENSIONS = [".mts", ".cts", ".mjs", ".cjs", ".tsx", ".jsx", ".ts", ".js"];

function diffFileTier(path: string): DiffFileTier {
  const segments = path.split("/");
  const name = segments.at(-1) ?? "";
  if (
    GENERATED_FILE_NAMES.has(name) ||
    name.endsWith(".snap") ||
    name.endsWith(".min.js") ||
    name.endsWith(".min.css") ||
    /\.generated\./.test(name) ||
    segments.slice(0, -1).some((segment) => GENERATED_DIRECTORIES.has(segment))
  ) {
    return "generated";
  }
  if (
    /\.(?:test|spec)\./.test(name) ||
    segments.slice(0, -1).some((segment) => TEST_DIRECTORIES.has(segment))
  ) {
    return "test";
  }
  return "source";
}

function stripExtension(path: string): string {
  const dot = path.lastIndexOf(".");
  const slash = path.lastIndexOf("/");
  return dot > slash ? path.slice(0, dot) : path;
}

function baseName(path: string): string {
  return stripExtension(path.split("/").at(-1) ?? "");
}

// Import specifiers omit module extensions but keep dotted names such as `b.logic`, so module-map
// keys strip only the extensions an import could omit.
function stripModuleExtension(path: string): string {
  const extension = MODULE_EXTENSIONS.find((candidate) => path.endsWith(candidate));
  return extension === undefined ? path : path.slice(0, -extension.length);
}

function moduleName(path: string): string {
  return stripModuleExtension(path.split("/").at(-1) ?? "");
}

function resolveRelative(fromPath: string, specifier: string): string {
  const segments = fromPath.split("/").slice(0, -1);
  for (const part of specifier.split("/")) {
    if (part === "." || part === "") continue;
    if (part === "..") segments.pop();
    else segments.push(part);
  }
  return segments.join("/");
}

export interface ImportSpecifierMatch {
  readonly start: number;
  readonly end: number;
  readonly specifier: string;
}

function isAsciiWord(char: string): boolean {
  const code = char.charCodeAt(0);
  return (
    (code >= 48 && code <= 57) ||
    (code >= 65 && code <= 90) ||
    (code >= 97 && code <= 122) ||
    code === 95
  );
}

function skipWhitespace(text: string, from: number, meter?: LinearScanMeter): number {
  let end = from;
  while (end < text.length) {
    if (meter) meter.steps += 1;
    if (!isJsWhitespace(text.charAt(end))) break;
    end += 1;
  }
  return end;
}

/**
 * Replaces the global import regex. Failed keyword candidates never rescan quote contents because
 * NextCharIndex computes each next-quote table once; whitespace runs contain no later keyword start.
 */
export function scanImportSpecifiers(
  line: string,
  meter?: LinearScanMeter,
): ImportSpecifierMatch[] {
  const singleQuote = new NextCharIndex(line, meter);
  const doubleQuote = new NextCharIndex(line, meter);
  const matches: ImportSpecifierMatch[] = [];
  let index = 0;
  while (index < line.length) {
    if (meter) meter.steps += 1;
    const boundary = index === 0 || !isAsciiWord(line.charAt(index - 1));
    let cursor = -1;
    if (boundary && line.startsWith("from", index)) {
      cursor = index + 4;
    } else if (boundary && line.startsWith("import", index)) {
      cursor = index + 6;
    } else if (boundary && line.startsWith("require", index)) {
      cursor = skipWhitespace(line, index + 7, meter);
      if (line.charAt(cursor) !== "(") {
        index += 1;
        continue;
      }
      cursor += 1;
    } else {
      index += 1;
      continue;
    }

    cursor = skipWhitespace(line, cursor, meter);
    if (line.charAt(cursor) === "(") cursor += 1;
    cursor = skipWhitespace(line, cursor, meter);
    const quote = line.charAt(cursor);
    if (quote !== "'" && quote !== '"') {
      index += 1;
      continue;
    }
    const captureStart = cursor + 1;
    const nextSingle = singleQuote.next("'", captureStart);
    const nextDouble = doubleQuote.next('"', captureStart);
    const captureEnd =
      nextSingle < 0 ? nextDouble : nextDouble < 0 ? nextSingle : Math.min(nextSingle, nextDouble);
    if (captureEnd <= captureStart) {
      index += 1;
      continue;
    }
    matches.push({
      start: index,
      end: captureEnd + 1,
      specifier: line.slice(captureStart, captureEnd),
    });
    index = captureEnd + 1;
  }
  return matches;
}

function isLineTerminator(char: string): boolean {
  return char === "\n" || char === "\r" || char === "\u2028" || char === "\u2029";
}

/** Replaces an unanchored `marker.*$` regex without crossing JavaScript line terminators. */
function stripLastLineSuffix(
  text: string,
  markers: ReadonlyArray<string>,
  meter?: LinearScanMeter,
): string {
  const end = text.length;
  let start = end;
  while (start > 0) {
    if (meter) meter.steps += 1;
    if (isLineTerminator(text.charAt(start - 1))) break;
    start -= 1;
  }
  for (let index = start; index < end; index += 1) {
    if (meter) meter.steps += 1;
    if (markers.some((marker) => text.startsWith(marker, index) && index + marker.length <= end)) {
      return text.slice(0, index) + text.slice(end);
    }
  }
  return text;
}

export function stripBundlerQuery(specifier: string, meter?: LinearScanMeter): string {
  return stripLastLineSuffix(specifier, ["?"], meter);
}

export function stripTestFileSuffix(name: string, meter?: LinearScanMeter): string {
  return stripLastLineSuffix(name, [".test.", ".spec."], meter);
}

function importedPaths(
  path: string,
  lines: ReadonlyArray<string>,
  byModulePath: ReadonlyMap<string, string>,
  byModuleName: ReadonlyMap<string, string>,
): ReadonlySet<string> {
  const imported = new Set<string>();
  for (const line of lines) {
    for (const match of scanImportSpecifiers(line)) {
      // Bundler queries such as `?worker` or `?url` name the same file.
      const specifier = stripBundlerQuery(match.specifier);
      const resolved = stripModuleExtension(
        specifier.startsWith(".") ? resolveRelative(path, specifier) : specifier,
      );
      const target =
        byModulePath.get(resolved) ??
        byModulePath.get(`${resolved}/index`) ??
        byModuleName.get(moduleName(resolved));
      if (target !== undefined && target !== path) imported.add(target);
    }
  }
  return imported;
}

function orderByImports(
  paths: ReadonlyArray<string>,
  imports: ReadonlyMap<string, ReadonlySet<string>>,
): Array<string> {
  const remaining = new Set(paths);
  const ordered: Array<string> = [];
  const sorted = [...paths].sort((left, right) => left.localeCompare(right));
  while (remaining.size > 0) {
    const candidates = sorted.filter((path) => remaining.has(path));
    const next =
      candidates.find((path) =>
        [...(imports.get(path) ?? [])].every((dependency) => !remaining.has(dependency)),
      ) ?? required(candidates[0]);
    remaining.delete(next);
    ordered.push(next);
  }
  return ordered;
}

// `a.logic.test.ts` covers `a.logic.ts` while `a.browser.test.ts` covers `a.ts`, so the longest
// dotted prefix that names a source file wins.
function testedSourcePosition(path: string, sourcePositions: ReadonlyMap<string, number>): number {
  let name = stripTestFileSuffix(path.split("/").at(-1) ?? "");
  while (true) {
    const position = sourcePositions.get(name);
    if (position !== undefined) return position;
    const dot = name.lastIndexOf(".");
    if (dot <= 0) return Number.MAX_SAFE_INTEGER;
    name = name.slice(0, dot);
  }
}

function orderByImportsAndTier<F extends OrderableDiffFile>(
  files: ReadonlyArray<F>,
  pathOf: (file: F) => string,
): ReadonlyArray<F> {
  // A type change (file to symlink) is a delete and an add under one path; keep both.
  const byPath = new Map<string, F[]>();
  for (const file of files) {
    const path = pathOf(file);
    byPath.set(path, [...(byPath.get(path) ?? []), file]);
  }
  const tiers = new Map<string, DiffFileTier>();
  for (const path of byPath.keys()) tiers.set(path, diffFileTier(path));

  const sourcePaths = [...byPath.keys()].filter((path) => tiers.get(path) === "source");
  const byModulePath = new Map<string, string>();
  const ambiguousModuleNames = new Set<string>();
  const byModuleName = new Map<string, string>();
  for (const path of sourcePaths) {
    byModulePath.set(stripModuleExtension(path), path);
    const name = moduleName(path);
    if (byModuleName.has(name)) ambiguousModuleNames.add(name);
    byModuleName.set(name, path);
  }
  for (const name of ambiguousModuleNames) byModuleName.delete(name);

  const imports = new Map<string, ReadonlySet<string>>();
  for (const path of sourcePaths) {
    const lines = required(byPath.get(path)).flatMap((file) => [
      ...file.additionLines,
      ...file.deletionLines,
    ]);
    imports.set(path, importedPaths(path, lines, byModulePath, byModuleName));
  }
  const orderedSource = orderByImports(sourcePaths, imports);

  const sourcePositions = new Map<string, number>();
  orderedSource.forEach((path, index) => {
    const base = baseName(path);
    if (!sourcePositions.has(base)) sourcePositions.set(base, index);
  });
  const orderedTests = [...byPath.keys()]
    .filter((path) => tiers.get(path) === "test")
    .sort((left, right) => {
      return (
        testedSourcePosition(left, sourcePositions) -
          testedSourcePosition(right, sourcePositions) || left.localeCompare(right)
      );
    });

  const orderedGenerated = [...byPath.keys()]
    .filter((path) => tiers.get(path) === "generated")
    .sort((left, right) => left.localeCompare(right));

  return [...orderedSource, ...orderedTests, ...orderedGenerated].flatMap((path) =>
    required(byPath.get(path)),
  );
}

/** Where each file, and each directory (with a trailing slash), first appears in `paths`. */
export function diffFileTreePositions(paths: ReadonlyArray<string>): ReadonlyMap<string, number> {
  const positions = new Map<string, number>();
  paths.forEach((path, index) => {
    positions.set(path, index);
    let separator = path.indexOf("/");
    while (separator !== -1) {
      const directory = path.slice(0, separator + 1);
      if (!positions.has(directory)) positions.set(directory, index);
      separator = path.indexOf("/", separator + 1);
    }
  });
  return positions;
}

function orderLikeTree<F>(files: ReadonlyArray<F>, pathOf: (file: F) => string): ReadonlyArray<F> {
  const paths = files.map(pathOf);
  const positions = diffFileTreePositions(paths);
  const keys = paths.map((path) => {
    const key: number[] = [];
    let separator = path.indexOf("/");
    while (separator !== -1) {
      const directory = path.slice(0, separator + 1);
      key.push(required(positions.get(directory)));
      separator = path.indexOf("/", separator + 1);
    }
    key.push(required(positions.get(path)));
    return key;
  });
  return files
    .map((file, index) => ({ file, key: required(keys[index]) }))
    .sort((left, right) => {
      const length = Math.min(left.key.length, right.key.length);
      for (let index = 0; index < length; index++) {
        const difference = required(left.key[index]) - required(right.key[index]);
        if (difference !== 0) return difference;
      }
      return left.key.length - right.key.length;
    })
    .map(({ file }) => file);
}

/**
 * Review order shared by every client: dependencies before dependents, tests after their source,
 * generated files last, then regrouped so each directory stays contiguous and a file tree built
 * from `diffFileTreePositions` lists files in the same order.
 */
export function orderDiffFilesForReview<F extends OrderableDiffFile>(
  files: ReadonlyArray<F>,
  pathOf: (file: F) => string,
): ReadonlyArray<F> {
  return orderLikeTree(orderByImportsAndTier(files, pathOf), pathOf);
}
