// REJ-06 static private-SPI gate: production Rust crates, macOS native Swift/ObjC/C sources, and helper build scripts
// must never link, dlsym, or reference private macOS SPIs (SkyLight, CGS/SLS/SLPS, _AXUIElementGetWindow, or named
// PrivateFrameworks/*.framework paths). Public CoreGraphics CGSession.h symbols (CGSessionCopyCurrentDictionary,
// kCGSSession*, CGSSessionScreenIsLocked) and CGSize* remain allowed.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { maskCLikeComments } from "./os-side-effects.ts";
import { isProductionRust, normalizeRepoPath, rustProductionMask } from "./ratchet-source.ts";
import type { RatchetFinding } from "./ratchets.ts";

export const PRIVATE_SPI_RATCHET_ID = "macos-private-spi-symbols" as const;

export const PRIVATE_SPI_DESCRIPTION =
  "Private macOS SPI symbols (SkyLight, CGS/SLS/SLPS, _AXUIElementGetWindow, PrivateFrameworks/*.framework) in production Rust, Swift, ObjC/C and helper build scripts (REJ-06; scripts/lib/ratchet-private-spi.ts)";

const TEST_OR_FIXTURE_PATH = /(?:^|\/)(?:tests?|testdata|fixtures?|Tests|__tests__|target|generated|_generated|examples|benches)\//u;
const SWIFT_SOURCE = /^apps\/desktop\/native\/.+\.swift$/u;
const OBJC_OR_C_SOURCE = /^(?:crates|apps\/desktop\/native)\/.+\.(?:m|mm|c|h|hpp)$/u;
const BUILD_SCRIPT_SOURCE = /^(?:scripts\/build-(?:computer-use-helper|dev-app)\.sh|apps\/desktop\/scripts\/.+\.[cm]?[jt]s)$/u;

/** Exact public CoreGraphics symbols whose prefix happens to match _?CGS[A-Z]. */
const PUBLIC_CGS_SYMBOLS: ReadonlySet<string> = new Set([
  "CGSSessionScreenIsLocked",
]);

/** Exact non-SPI acronyms whose prefix happens to match _?SLS[A-Z]. */
const NON_SPI_SLS_TOKENS: ReadonlySet<string> = new Set([
  "SLSA",
]);

interface SpiPattern {
  readonly rule: string;
  readonly pattern: RegExp;
  readonly allowExact?: ReadonlySet<string>;
}

const PRIVATE_SPI_PATTERNS: readonly SpiPattern[] = [
  { rule: "REJ-06/SkyLight", pattern: /(?<![A-Za-z0-9_])SkyLight(?![A-Za-z0-9_])/gu },
  { rule: "REJ-06/AXPrivate", pattern: /(?<![A-Za-z0-9_])_AXUIElementGetWindow(?![A-Za-z0-9_])/gu },
  { rule: "REJ-06/SLPS", pattern: /(?<![A-Za-z0-9_])_?SLPS[A-Za-z0-9_]*(?![A-Za-z0-9_])/gu },
  { rule: "REJ-06/SLS", pattern: /(?<![A-Za-z0-9_])_?SLS[A-Z][A-Za-z0-9_]*(?![A-Za-z0-9_])/gu, allowExact: NON_SPI_SLS_TOKENS },
  { rule: "REJ-06/CGS", pattern: /(?<![A-Za-z0-9_])_?CGS[A-Z][A-Za-z0-9_]*(?![A-Za-z0-9_])/gu, allowExact: PUBLIC_CGS_SYMBOLS },
  { rule: "REJ-06/PrivateFramework", pattern: /PrivateFrameworks\/[A-Za-z0-9_.-]+\.framework/gu },
];

export function isPrivateSpiSource(filePath: string): boolean {
  const file = normalizeRepoPath(filePath);
  if (TEST_OR_FIXTURE_PATH.test(file) || /(?:_tests?|\.test|\.spec)\.[^/]+$/u.test(file)) return false;
  if (file.endsWith(".rs")) return isProductionRust(file);
  if (SWIFT_SOURCE.test(file)) return true;
  if (OBJC_OR_C_SOURCE.test(file)) return true;
  if (BUILD_SCRIPT_SOURCE.test(file)) return true;
  return false;
}

/**
 * Blank Swift line comments and nested block comments without moving offsets or line numbers, keeping single-line,
 * multi-line ("""..."""), and extended-delimiter (#"..."#, #"""..."""#) string literals intact so dynamic dlsym/dlopen
 * strings stay visible.
 */
export function maskSwiftComments(text: string): string {
  const out = text.split("");
  const blank = (a: number, b: number) => {
    for (let k = a; k < b; k++) if (text[k] !== "\n") out[k] = " ";
  };
  for (let i = 0; i < text.length;) {
    if (text[i] === "/" && text[i + 1] === "/") {
      const end = text.indexOf("\n", i);
      const stop = end < 0 ? text.length : end;
      blank(i, stop);
      i = stop;
      continue;
    }
    if (text[i] === "/" && text[i + 1] === "*") {
      let depth = 1;
      let k = i + 2;
      while (k < text.length && depth > 0) {
        if (text[k] === "/" && text[k + 1] === "*") {
          depth++;
          k += 2;
        } else if (text[k] === "*" && text[k + 1] === "/") {
          depth--;
          k += 2;
        } else {
          k++;
        }
      }
      blank(i, k);
      i = k;
      continue;
    }
    // Extended string delimiter (#+" or #+""") or plain string (" or """).
    let hashes = 0;
    while (text[i + hashes] === "#") hashes++;
    if (text[i + hashes] === '"') {
      const quoteStart = i + hashes;
      const isTriple = text.startsWith('"""', quoteStart);
      const closeDelim = (isTriple ? '"""' : '"') + "#".repeat(hashes);
      i = quoteStart + (isTriple ? 3 : 1);
      while (i < text.length) {
        if (text[i] === "\\" && hashes === 0) {
          i += 2;
          continue;
        }
        if (text.startsWith(closeDelim, i)) {
          i += closeDelim.length;
          break;
        }
        if (!isTriple && text[i] === "\n") break;
        i++;
      }
      continue;
    }
    i++;
  }
  return out.join("");
}

/** Blank # comments in shell scripts while keeping quoted strings and parameter expansions intact. */
export function maskShellComments(text: string): string {
  const out = text.split("");
  const blank = (a: number, b: number) => {
    for (let k = a; k < b; k++) if (text[k] !== "\n") out[k] = " ";
  };
  let quote: "'" | '"' | null = null;
  for (let i = 0; i < text.length;) {
    const ch = text[i];
    if (quote === "'") {
      if (ch === "'") quote = null;
      i++;
      continue;
    }
    if (quote === '"') {
      if (ch === "\\") {
        i += 2;
        continue;
      }
      if (ch === '"') quote = null;
      i++;
      continue;
    }
    if (ch === "\\") {
      i += 2;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      i++;
      continue;
    }
    if (ch === "#") {
      const prev = i === 0 ? "\n" : (text[i - 1] ?? "");
      if (prev === "\n" || prev === " " || prev === "\t" || prev === ";" || prev === "(") {
        const end = text.indexOf("\n", i);
        const stop = end < 0 ? text.length : end;
        blank(i, stop);
        i = stop;
        continue;
      }
    }
    i++;
  }
  return out.join("");
}

function maskSourceForSpiScan(file: string, text: string): string {
  if (file.endsWith(".rs")) return rustProductionMask(text, true);
  if (file.endsWith(".swift")) return maskSwiftComments(text);
  if (file.endsWith(".sh")) return maskShellComments(text);
  return maskCLikeComments(text, false, false);
}

const SPI_FAST_HINT = /(?:SkyLight|_AXUIElementGetWindow|SLPS|SLS[A-Z]|CGS[A-Z]|PrivateFrameworks\/)/u;

/** REJ-06 private-SPI findings in a single source file. */
export function analyzePrivateSpiSource(filePath: string, text: string): RatchetFinding[] {
  const file = normalizeRepoPath(filePath);
  if (!isPrivateSpiSource(file) || !SPI_FAST_HINT.test(text)) return [];
  const code = maskSourceForSpiScan(file, text);
  const findings: RatchetFinding[] = [];
  for (const { rule, pattern, allowExact } of PRIVATE_SPI_PATTERNS) {
    for (const m of code.matchAll(pattern)) {
      const token = m[0];
      if (allowExact?.has(token)) continue;
      const line = (code.slice(0, m.index).match(/\n/gu)?.length ?? 0) + 1;
      findings.push({
        ratchet: PRIVATE_SPI_RATCHET_ID,
        file,
        line,
        detail: `${rule}: ${token}`,
      });
    }
  }
  return findings.sort((a, b) => (a.line !== b.line ? a.line - b.line : a.detail.localeCompare(b.detail)));
}

const PRIVATE_SPI_SCAN_ROOTS = [
  "crates",
  "apps/desktop/native",
  "apps/desktop/scripts",
  "scripts/build-computer-use-helper.sh",
  "scripts/build-dev-app.sh",
] as const;

export function listPrivateSpiFiles(repoRoot: string): string[] {
  const raw = NodeChildProcess.execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", ...PRIVATE_SPI_SCAN_ROOTS],
    { cwd: repoRoot, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  const unique = new Set<string>();
  for (const entry of raw.split("\0")) {
    if (!entry || !isPrivateSpiSource(entry)) continue;
    try {
      if (NodeFS.statSync(NodePath.join(repoRoot, entry)).isFile()) unique.add(entry);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    }
  }
  return [...unique].sort();
}

export function measurePrivateSpiRatchet(
  repoRoot: string,
  testOnlyRust: ReadonlySet<string> = new Set(),
): RatchetFinding[] {
  const findings: RatchetFinding[] = [];
  for (const file of listPrivateSpiFiles(repoRoot)) {
    if (file.endsWith(".rs") && testOnlyRust.has(file)) continue;
    const text = NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8");
    findings.push(...analyzePrivateSpiSource(file, text));
  }
  return findings;
}
