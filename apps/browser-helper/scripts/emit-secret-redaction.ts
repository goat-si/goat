// Compiles @goat2/secret-redaction into dist/node_modules/@goat2/secret-redaction so dist/*.js resolves
// the compiled JS copy + rules.json in both dev and packaged app builds (mirrors apps/desktop/scripts/emit-secret-redaction.ts).
import { execFileSync } from "node:child_process";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const helperRoot = fileURLToPath(new URL("..", import.meta.url));
const out = join(helperRoot, "dist", "node_modules", "@goat2", "secret-redaction");
const source = JSON.parse(
  readFileSync(join(helperRoot, "..", "..", "packages", "secret-redaction", "package.json"), "utf8"),
) as { readonly name: string; readonly version: string };

rmSync(out, { recursive: true, force: true });
const tsc = createRequire(import.meta.url).resolve("typescript/bin/tsc");
execFileSync(process.execPath, [tsc, "-p", join(helperRoot, "tsconfig.redaction.json")], { windowsHide: true, stdio: "inherit" });
writeFileSync(
  join(out, "package.json"),
  `${JSON.stringify(
    {
      name: source.name,
      version: source.version,
      private: true,
      type: "module",
      exports: { ".": "./src/index.js", "./rules.json": "./rules.json" },
    },
    null,
    2,
  )}\n`,
);
