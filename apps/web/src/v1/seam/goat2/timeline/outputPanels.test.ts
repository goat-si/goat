import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

// Lane F (owner P1 2026-12-01; recorded in scripts/v1-lift.d/timeline_render.txt): v1's two output panels render a failed
// read through seam OutputLoadError. Without the import and the one changed line, each lifted file is v1's byte for byte.
const IMPORT = 'import { OutputLoadError } from "./OutputLoadError";\n';
const FILES = [
  { file: "CommandOutputPanel.tsx", v1: "26cbb02cd6e7ca2e49c04751bd8f5613bcb27aa625ad6ff26bf9a466ef86d223",
    adapted: "    if (error) return <OutputLoadError error={error} />;", original: "    if (error) return <div className=\"text-destructive\">Couldn&apos;t load output: {error}</div>;" },
  { file: "V2ItemInspector.tsx", v1: "34ff28f886d9ebed06316e07220c460ace7d36a96d16e9d35bf1e56ca62342f5",
    adapted: "    <OutputLoadError error={props.error} />", original: "    <div className=\"text-destructive\">Couldn&apos;t load output: {props.error}</div>" },
];

describe("v1 output panels: OutputLoadError (recorded adaptation)", () => {
  for (const f of FILES) {
    it(f.file + " is v1's byte for byte without the adaptation", () => {
      let source = readFileSync(fileURLToPath(new URL("../../../components/chat/" + f.file, import.meta.url)), "utf8");
      expect(source.split(IMPORT).length - 1).toBe(1);
      expect(source.split(f.adapted).length - 1).toBe(1);
      source = source.replace(IMPORT, () => "").replace(f.adapted, () => f.original);
      expect(createHash("sha256").update(source).digest("hex")).toBe(f.v1);
    });
  }
});
