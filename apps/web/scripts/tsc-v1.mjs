// Typechecks the lifted v1 tree (tsconfig.v1.json, or the project named as the first argument) with the module graph the
// web bundle has. src/v1/workspace-bridges.json (hand-maintained) lists the modules of the in-place workspace packages
// (packages/{contracts,shared,client-runtime,pen-protocol}) that the web answers from the seam, and vite-plugin-v1.ts hands that seam module to every relative
// import of them from inside those packages. tsc cannot redirect a relative import, so it would type those imports
// against the package originals and pull in GOAT 2 package code the web never loads; this driver resolves them the
// way the plugin does (devlog 2026-12-08-v1-packages-mirror-cleanup-phase3). Everything else is plain tsc --noEmit.
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const webRoot = path.resolve(fileURLToPath(new URL("..", import.meta.url)));
const repoRoot = path.resolve(webRoot, "../..");
const v1Dir = path.join(webRoot, "src", "v1");
const readJson = (file) => {
  const value = JSON.parse(readFileSync(file, "utf8"));
  delete value["//"];
  return value;
};
const bridges = new Map(
  Object.entries(readJson(path.join(v1Dir, "workspace-bridges.json"))).map(([file, seam]) => [
    path.join(repoRoot, file),
    path.join(repoRoot, seam),
  ]),
);
// Same rule as vite-plugin-v1.ts: one of the relocated GOAT 1 packages is in place when aliases.json targets it.
const packageRoots = [
  ...new Set(
    Object.values(readJson(path.join(v1Dir, "aliases.json")))
      .map((target) => /^packages\/(?:contracts|shared|client-runtime|pen-protocol)\//.exec(target)?.[0])
      .filter(Boolean)
      .map((root) => path.join(repoRoot, root)),
  ),
];
const inPackage = (file) => packageRoots.some((root) => path.resolve(file).startsWith(root));

const project = path.resolve(webRoot, process.argv[2] ?? "tsconfig.v1.json");
const formatHost = {
  getCanonicalFileName: (file) => file,
  getCurrentDirectory: () => webRoot,
  getNewLine: () => ts.sys.newLine,
};
const report = (diagnostics) => {
  if (diagnostics.length > 0) process.stdout.write(ts.formatDiagnostics(diagnostics, formatHost));
};
const config = ts.getParsedCommandLineOfConfigFile(project, { noEmit: true }, {
  ...ts.sys,
  onUnRecoverableConfigFileDiagnostic: (diagnostic) => {
    report([diagnostic]);
    process.exit(2);
  },
});
if (config.errors.length > 0) {
  report(config.errors);
  process.exit(2);
}
const host = ts.createCompilerHost(config.options);
const cache = ts.createModuleResolutionCache(webRoot, (file) => file, config.options);
host.resolveModuleNameLiterals = (literals, containingFile, redirectedReference, options, containingSourceFile) =>
  literals.map((literal) => {
    const mode = ts.getModeForUsageLocation(containingSourceFile, literal, options);
    const resolved = ts.resolveModuleName(literal.text, containingFile, options, host, cache, redirectedReference, mode);
    const file = resolved.resolvedModule?.resolvedFileName;
    const seam = file && literal.text.startsWith(".") && inPackage(containingFile) ? bridges.get(path.resolve(file)) : undefined;
    if (!seam) return resolved;
    return { resolvedModule: { ...resolved.resolvedModule, resolvedFileName: seam, isExternalLibraryImport: false } };
  });
const program = ts.createProgram({ rootNames: config.fileNames, options: config.options, host, projectReferences: config.projectReferences });
const diagnostics = ts.sortAndDeduplicateDiagnostics(ts.getPreEmitDiagnostics(program));
report(diagnostics);
process.exit(diagnostics.some((diagnostic) => diagnostic.category === ts.DiagnosticCategory.Error) ? 2 : 0);
