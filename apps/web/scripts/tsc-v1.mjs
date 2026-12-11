// Typechecks the lifted v1 tree (tsconfig.v1.json, or the project named as the first argument): plain tsc --noEmit
// through the compiler API, run with a larger heap by the typecheck scripts. Until Stage 3 PR-5 it also redirected
// relative imports inside the workspace packages to the seam modules src/v1/workspace-bridges.json listed; the packages
// now resolve their own imports, in Vite as in tsc (devlog 2026-12-11-stage3-pr5-remove-package-bridges).
import path from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const webRoot = path.resolve(fileURLToPath(new URL("..", import.meta.url)));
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
const program = ts.createProgram({ rootNames: config.fileNames, options: config.options, projectReferences: config.projectReferences });
const diagnostics = ts.sortAndDeduplicateDiagnostics(ts.getPreEmitDiagnostics(program));
report(diagnostics);
process.exit(diagnostics.some((diagnostic) => diagnostic.category === ts.DiagnosticCategory.Error) ? 2 : 0);
