// Lane P3-B slice 2a: puts @goat2/secret-redaction (packages/secret-redaction, lane P3-V) into
// dist/node_modules/@goat2/secret-redaction so dist/preview/CaptureRedaction.js resolves it from dist, in dev
// (electron .) and in the packaged app (scripts/build-dev-app.sh copies dist). tsconfig.redaction.json compiles
// src/index.ts and copies the JSON files it reads; this script adds a package.json whose exports point at the compiled file.
// src/preview/secretRedactionDist.test.ts checks the copied rules.json still equals the package's.
import { execFileSync } from "node:child_process";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { join } from "node:path";

const desktop = fileURLToPath(new URL("..", import.meta.url));
const out = join(desktop, "dist", "node_modules", "@goat2", "secret-redaction");
const source = JSON.parse(
  readFileSync(join(desktop, "..", "..", "packages", "secret-redaction", "package.json"), "utf8"),
) as { readonly name: string; readonly version: string };

rmSync(out, { recursive: true, force: true });
const tsc = createRequire(import.meta.url).resolve("typescript/bin/tsc");
execFileSync(process.execPath, [tsc, "-p", join(desktop, "tsconfig.redaction.json")], { windowsHide: true, stdio: "inherit" });
writeFileSync(
  join(out, "package.json"),
  `${JSON.stringify(
    {
      name: source.name,
      version: source.version,
      private: true,
      type: "module",
      exports: {
        ".": "./src/index.js",
        "./network-ranges.json": "./network-ranges.json",
        "./rules.json": "./rules.json",
        "./sensitive-surfaces.json": "./sensitive-surfaces.json",
      },
    },
    null,
    2,
  )}\n`,
);
