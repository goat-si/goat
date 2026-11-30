import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

// parts.tsx is generated from the Paper boards plus the value overlay (theme tokens, dark-mode fix 6c24a11;
// scripts/paper-parts.d/overlay.json). A hand edit that the overlay does not hold would be lost on the next
// regeneration (the white dark-mode surfaces would come back), so generation must reproduce the file exactly.
describe("paper parts", () => {
  it("parts.tsx is exactly what scripts/paper-parts.py generates from the boards and the overlay", () => {
    const root = fileURLToPath(new URL("../../../..", import.meta.url));
    const out = execFileSync("python3", ["scripts/paper-parts.py", "--check", "apps/web/src/paper/parts.tsx"], { cwd: root, encoding: "utf8" });
    expect(out).toContain("matches");
  });
});
