// Part 3 closed with zero "not built yet" shells: apps/web/src/planned/ (registry, Planned badge, plannedProps) was
// retired. A surface that is not built is absent; a file without a viewer shows the "no preview" state. These guards
// keep dead shells from coming back (docs/structure/60_planned.md).
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const SRC_ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");

function collectSourceFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir)) {
    const full = join(dir, entry);
    if (statSync(full).isDirectory()) out.push(...collectSourceFiles(full));
    else if (/\.(ts|tsx)$/.test(entry) && !/\.(test|spec)\.(ts|tsx)$/.test(entry)) out.push(full);
  }
  return out;
}

describe("no planned shells", () => {
  it("has no planned registry and no source that draws a planned shell", () => {
    expect(existsSync(join(SRC_ROOT, "planned"))).toBe(false);
    const offenders = collectSourceFiles(SRC_ROOT)
      .filter((file) => /planned\/(Planned|registry)|plannedProps\(|data-planned/.test(readFileSync(file, "utf8")))
      .map((file) => relative(SRC_ROOT, file));
    expect(offenders).toEqual([]);
  });

  it("ThreadMode/ThreadFrame carry no dead thread-details stub", () => {
    const threadModeDir = join(SRC_ROOT, "threads/thread-mode");
    const threadMode = [join(SRC_ROOT, "threads/ThreadMode.tsx"), ...readdirSync(threadModeDir).map((name) => join(threadModeDir, name))]
      .map((file) => readFileSync(file, "utf8"))
      .join("\n");
    const threadFrame = readFileSync(join(SRC_ROOT, "threads/ThreadFrame.tsx"), "utf8");
    expect(threadMode).not.toContain('plannedProps("thread-details")');
    expect(threadFrame).not.toContain("{...menu}");
  });

  it("keeps SkillsMcpSettingsScreen free of stale Slice 2 roadmap wording", () => {
    const screen = readFileSync(join(SRC_ROOT, "v1/seam/goat2/SkillsMcpSettingsScreen.tsx"), "utf8");
    expect(screen).not.toMatch(/Slice 2/i);
  });

  it("omits the empty Machines placeholder section from the bot Overview panel", () => {
    // The app shell is App.tsx and the modules it re-exports from src/app/.
    const app = [join(SRC_ROOT, "App.tsx"), ...readdirSync(join(SRC_ROOT, "app")).filter((f) => f.endsWith(".tsx")).map((f) => join(SRC_ROOT, "app", f))]
      .map((file) => readFileSync(file, "utf8"))
      .join("\n");
    expect(app).not.toContain('<P.PanelSection label="Machines"');
  });
});
