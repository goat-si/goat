// Runs Vite's own CLI with VITE_GOAT2_MODE=prototype (the in-page demo host, src/host/HostProvider.tsx) and this script's
// arguments, on every OS (#5549): pnpm runs package scripts through cmd.exe on Windows, where the POSIX
// `VITE_GOAT2_MODE=prototype vite` is not a command. A non-empty value already set in the environment wins. Vite runs
// in this process (its bin reads process.argv from index 2 on), so its output, signals and exit code are its own.
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { pathToFileURL } from "node:url";

if (!process.env.VITE_GOAT2_MODE) process.env.VITE_GOAT2_MODE = "prototype";

const manifest = createRequire(import.meta.url).resolve("vite/package.json");
const { bin } = JSON.parse(readFileSync(manifest, "utf8"));
await import(pathToFileURL(path.join(path.dirname(manifest), typeof bin === "string" ? bin : bin.vite)).href);
