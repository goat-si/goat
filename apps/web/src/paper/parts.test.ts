import { execFileSync, spawnSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

// The barrel and per-board files are one generated parts text (overlay in scripts/paper-parts.d/overlay.json,
// frozen thread parts in scripts/paper-parts.d/frozen-thread.tsx) split by board.
const BODY_MARK = "// @paper-parts-body\n";
const BARREL_MARK = "// @paper-parts-barrel\n";
const SEGMENT_RE = new RegExp("^// @paper-parts-segment (\\d+)\\n", "gm");

function countLines(text: string): number {
  if (text === "") return 0;
  let lines = 0;
  for (let index = text.indexOf("\n"); index !== -1; index = text.indexOf("\n", index + 1)) lines += 1;
  return text.endsWith("\n") ? lines : lines + 1;
}

/** Strip split headers and restore segment order. Independent of scripts/paper-parts.py. */
function joinBoardFiles(root: string): string {
  const barrel = readFileSync(join(root, "apps/web/src/paper/parts.tsx"), "utf8");
  const at = barrel.indexOf(BARREL_MARK);
  if (at < 0 || barrel.indexOf(BARREL_MARK, at + BARREL_MARK.length) !== -1) throw new Error("barrel mark");
  const dir = join(root, "apps/web/src/paper/parts");
  const segments = new Map<number, string>();
  for (const name of readdirSync(dir)) {
    if (!name.endsWith(".tsx")) continue;
    const text = readFileSync(join(dir, name), "utf8");
    const bodyAt = text.indexOf(BODY_MARK);
    if (bodyAt < 0 || text.indexOf(BODY_MARK, bodyAt + BODY_MARK.length) !== -1) throw new Error(name);
    const body = text.slice(bodyAt + BODY_MARK.length);
    SEGMENT_RE.lastIndex = 0;
    const hits = [...body.matchAll(SEGMENT_RE)];
    if (hits.length === 0 || hits[0]?.index !== 0) throw new Error(name + " segments");
    for (let i = 0; i < hits.length; i += 1) {
      const hit = hits[i];
      const next = hits[i + 1];
      if (hit?.index === undefined || hit[1] === undefined) throw new Error(name);
      const from = hit.index + hit[0].length;
      const to = next?.index ?? body.length;
      const idx = Number(hit[1]);
      if (segments.has(idx)) throw new Error("duplicate segment " + String(idx));
      segments.set(idx, body.slice(from, to));
    }
  }
  let out = barrel.slice(0, at);
  for (let i = 0; i < segments.size; i += 1) {
    const blob = segments.get(i);
    if (blob === undefined) throw new Error("missing segment " + String(i));
    out += blob;
  }
  return out;
}

describe("paper parts", () => {
  const root = fileURLToPath(new URL("../../../..", import.meta.url));

  it("parts.tsx keeps every overlay token and frozen thread part intact", () => {
    const out = execFileSync("python3", ["scripts/paper-parts.py", "--check-overlay", "apps/web/src/paper/parts.tsx"], { cwd: root, encoding: "utf8" });
    expect(out).toContain("matches");

    const exportsDir = process.env.GOAT2_PAPER_EXPORTS;
    if (exportsDir) {
      const fullOut = execFileSync("python3", ["scripts/paper-parts.py", "--check", "apps/web/src/paper/parts.tsx", exportsDir], { cwd: root, encoding: "utf8" });
      expect(fullOut).toContain("matches");
    }
  });

  it("requires an explicit Paper export directory for --check", () => {
    const res = spawnSync("python3", ["scripts/paper-parts.py", "--check", "apps/web/src/paper/parts.tsx"], { cwd: root, encoding: "utf8" });
    expect(res.status).not.toBe(0);
    expect(res.stderr).toContain("export directory");
  });

  it("splits the board files so joining them is the single parts text", () => {
    const joined = joinBoardFiles(root);
    const printed = execFileSync("python3", ["scripts/paper-parts.py", "--print-join", "apps/web/src/paper/parts.tsx"], {
      cwd: root,
      encoding: "utf8",
    });
    if (printed !== joined) {
      const n = Math.min(printed.length, joined.length);
      let at = 0;
      while (at < n && printed[at] === joined[at]) at += 1;
      expect.fail(
        "join mismatch at " +
          String(at) +
          " " +
          JSON.stringify(printed.slice(at, at + 40)) +
          " vs " +
          JSON.stringify(joined.slice(at, at + 40)),
      );
    }
    const check = execFileSync("python3", ["scripts/paper-parts.py", "--check-split", "apps/web/src/paper/parts.tsx"], {
      cwd: root,
      encoding: "utf8",
    });
    expect(check).toContain("byte-identical");
    expect(joined).toContain("export function Frame");
    expect(joined).not.toContain("@paper-parts");
    const paperDir = join(root, "apps/web/src/paper");
    const files = [
      join(paperDir, "parts.tsx"),
      ...readdirSync(join(paperDir, "parts"))
        .filter((name) => name.endsWith(".tsx"))
        .map((name) => join(paperDir, "parts", name)),
    ];
    let elExports = 0;
    for (const file of files) {
      const text = readFileSync(file, "utf8");
      expect(countLines(text), file).toBeLessThanOrEqual(1000);
      for (const line of text.split("\n")) if (line.startsWith("export type El ")) elExports += 1;
    }
    expect(elExports).toBe(1);
    expect(readFileSync(files[0] ?? "", "utf8")).not.toContain("export function");
  });
});
