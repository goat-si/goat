// Workspace modules Metro swaps for a mobile stand-in (metro.config.js "resolveRequest"); the startup
// graph guard (src/startupModuleGraph.test.ts) follows the same map. Paths are relative to the
// workspace root. The stand-in itself still resolves the original, so it can load it later.
module.exports = {
  // remark-math pulls micromark-extension-math, whose HTML half imports KaTeX (about 620 KB); the
  // stand-in loads the parser on the first text that can hold math instead of at app start.
  "packages/v1/shared/src/markdownMath.ts": "apps/mobile/src/lib/markdownMathDeferred.ts",
};
