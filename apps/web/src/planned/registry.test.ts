import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { PLANNED } from "./registry.ts";

const SRC_ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");

function collectSourceFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir)) {
    const full = join(dir, entry);
    if (statSync(full).isDirectory()) {
      out.push(...collectSourceFiles(full));
    } else if (
      /\.(ts|tsx)$/.test(entry) &&
      !/\.(test|spec)\.(ts|tsx)$/.test(entry)
    ) {
      out.push(full);
    }
  }
  return out;
}

describe("planned/registry.ts consistency", () => {
  it("contains no orphaned entries without a non-test planned caller in apps/web/src", () => {
    const callerSources = collectSourceFiles(SRC_ROOT)
      .filter((file) => {
        const rel = relative(SRC_ROOT, file);
        return rel !== "planned/registry.ts" && rel !== "planned/Planned.tsx";
      })
      .map((file) => readFileSync(file, "utf8"))
      .filter((src) => /planned\/(Planned|registry)/.test(src));
    const combinedSource = callerSources.join("\n");

    const unusedKeys = Object.keys(PLANNED).filter(
      (key) => !combinedSource.includes(`"${key}"`) && !combinedSource.includes(`'${key}'`),
    );
    expect(unusedKeys).toEqual([]);
  });

  it("omits already-live features and ThreadMode/ThreadFrame carry no dead thread-details stub", () => {
    const keys = new Set(Object.keys(PLANNED));
    for (const liveKey of [
      "thread-details",
      "panel-files",
      "panel-diff",
      "settings-accounts",
      "runtime-picker-other",
      "terminal-lens",
      "thread-filters",
    ]) {
      expect(keys.has(liveKey)).toBe(false);
    }

    const threadModeDir = join(SRC_ROOT, "threads/thread-mode");
    const threadMode = [join(SRC_ROOT, "threads/ThreadMode.tsx"), ...readdirSync(threadModeDir).map((name) => join(threadModeDir, name))]
      .map((file) => readFileSync(file, "utf8"))
      .join("\n");
    const threadFrame = readFileSync(join(SRC_ROOT, "threads/ThreadFrame.tsx"), "utf8");
    expect(threadMode).not.toContain('plannedProps("thread-details")');
    expect(threadFrame).not.toContain("{...menu}");
  });

  it("keeps SkillsMcpSettingsScreen free of stale Slice 2 roadmap wording", () => {
    const screen = readFileSync(
      join(SRC_ROOT, "v1/seam/goat2/SkillsMcpSettingsScreen.tsx"),
      "utf8",
    );
    expect(screen).not.toMatch(/Slice 2/i);
  });

  it("omits the empty Machines placeholder section from the bot Overview panel", () => {
    // The app shell is App.tsx and the modules it re-exports from src/app/.
    const app = [join(SRC_ROOT, "App.tsx"), ...readdirSync(join(SRC_ROOT, "app")).filter((f) => f.endsWith(".tsx")).map((f) => join(SRC_ROOT, "app", f))]
      .map((file) => readFileSync(file, "utf8"))
      .join("\n");
    expect(app).not.toContain('<P.PanelSection label="Machines"');
  });

  it("keeps all PLANNED descriptions free of internal lane or slice codes", () => {
    for (const entry of Object.values(PLANNED)) {
      expect(entry.what).not.toMatch(/\(P3-[A-Z0-9]+\)|\(R-[A-Z0-9]+\)|Slice\s+\d+|—/i);
    }
  });
});
