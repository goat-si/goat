import { execFileSync, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

// parts.tsx is generated from exported Paper JSX boards plus the value overlay (theme tokens, dark-mode fix 6c24a11;
// scripts/paper-parts.d/overlay.json) and frozen thread parts (scripts/paper-parts.d/frozen-thread.tsx).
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
});
