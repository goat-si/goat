const fs = require("node:fs");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { getDefaultConfig } = require("expo/metro-config");
const { withUniwindConfig } = require("uniwind/metro");
const extraThemes = require("./generated-uniwind-theme-names.json");
const startupModuleRedirects = require("./startup-module-redirects.js");

/** @type {import("expo/metro-config").MetroConfig} */
const config = getDefaultConfig(__dirname);
const workspaceRoot = path.resolve(__dirname, "../..");
const generatedLicenseModuleRoot = path.join(__dirname, ".generated", "third-party-licenses");
const licenseGeneratorSource = path.join(
  workspaceRoot,
  "scripts",
  "lib",
  "third-party-licenses.ts",
);
const escapedWorkspaceRoot = workspaceRoot.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const generatedDeviceStreamRoot = path.join(__dirname, ".generated", "device-stream");
const generatedPreviewStreamRoot = path.join(__dirname, ".generated", "preview-stream");
const generatedNoteEditorRoot = path.join(__dirname, ".generated", "note-editor");
const redirectByFile = new Map(
  Object.entries(startupModuleRedirects).map(([from, to]) => [
    path.join(workspaceRoot, from),
    path.join(workspaceRoot, to),
  ]),
);
const upstreamResolveRequest = config.resolver?.resolveRequest;

config.watchFolders = [...new Set([...(config.watchFolders ?? []), workspaceRoot])];
config.resolver = {
  ...config.resolver,
  blockList: [
    ...(Array.isArray(config.resolver?.blockList)
      ? config.resolver.blockList
      : config.resolver?.blockList
        ? [config.resolver.blockList]
        : []),
    new RegExp(`${escapedWorkspaceRoot}[/\\\\]\\.t3[/\\\\].*`),
    // Dev homes and agent tools write here while Metro runs; each write would refresh the app.
    new RegExp(`${escapedWorkspaceRoot}[/\\\\]\\.(?:goat|codexclaw)[/\\\\].*`),
  ],
  extraNodeModules: {
    ...config.resolver?.extraNodeModules,
    "@goat/mobile-third-party-licenses": generatedLicenseModuleRoot,
    "@goat/mobile-device-stream": generatedDeviceStreamRoot,
    "@goat/mobile-preview-stream": generatedPreviewStreamRoot,
    "@goat/mobile-note-editor": generatedNoteEditorRoot,
  },
  // A redirected module resolves to its stand-in everywhere except inside the stand-in itself.
  resolveRequest(context, moduleName, platform) {
    const resolved = (upstreamResolveRequest ?? context.resolveRequest)(
      context,
      moduleName,
      platform,
    );
    const redirect =
      resolved.type === "sourceFile" ? redirectByFile.get(resolved.filePath) : undefined;
    return redirect === undefined || context.originModulePath === redirect
      ? resolved
      : { type: "sourceFile", filePath: redirect };
  },
};

async function writeFileIfChanged(filePath, contents) {
  try {
    if ((await fs.promises.readFile(filePath, "utf8")) === contents) return;
  } catch (error) {
    if (error?.code !== "ENOENT") throw error;
  }
  await fs.promises.writeFile(filePath, contents, "utf8");
}

async function generateMobileThirdPartyLicenses() {
  await fs.promises.mkdir(generatedLicenseModuleRoot, { recursive: true });
  const generatorVersion = (await fs.promises.stat(licenseGeneratorSource)).mtimeMs;
  const { generateThirdPartyLicenseManifest } = await import(
    `${pathToFileURL(licenseGeneratorSource).href}?version=${String(generatorVersion)}`
  );
  const manifest = await generateThirdPartyLicenseManifest({
    configFile: path.join(workspaceRoot, "third-party-licenses.config.json"),
    packageManifests: [{ bundle: "mobile", path: path.join(__dirname, "package.json") }],
  });

  await Promise.all([
    writeFileIfChanged(
      path.join(generatedLicenseModuleRoot, "index.js"),
      `module.exports = ${JSON.stringify(manifest)};\n`,
    ),
    writeFileIfChanged(
      path.join(generatedLicenseModuleRoot, "package.json"),
      '{"main":"index.js"}\n',
    ),
  ]);
}

async function prepareStreamScripts() {
  const { generateDeviceStreamScript, generatePreviewStreamScript } = await import(
    pathToFileURL(path.join(__dirname, "scripts", "generate-device-stream.mts")).href
  );
  const generateAll = () =>
    Promise.all([generateDeviceStreamScript(), generatePreviewStreamScript()]);
  await generateAll();
  if (process.env.NODE_ENV !== "production") {
    let rebuild = Promise.resolve();
    for (const [directory, files, generate] of [
      [
        "apps/mobile/src/features/devices",
        ["device-stream.browser.ts"],
        generateDeviceStreamScript,
      ],
      [
        "apps/mobile/src/features/browser",
        ["preview-stream.browser.ts"],
        generatePreviewStreamScript,
      ],
      ["packages/v1/client-runtime/src/device", ["stream.ts", "hubAccess.ts"], generateAll],
      [
        "packages/v1/client-runtime/src/preview",
        ["serverBrowserStream.ts"],
        generatePreviewStreamScript,
      ],
    ]) {
      fs.watch(path.join(workspaceRoot, directory), { persistent: false }, (_event, filename) => {
        if (filename && !files.includes(String(filename))) return;
        rebuild = rebuild
          .then(generate)
          .then(() => undefined)
          .catch((error) => {
            console.error("Could not rebuild a WebView stream script:", error);
          });
      });
    }
  }
}

// The editor ships as an HTML asset, so its code stays out of the startup JS bundle.
async function prepareNoteEditor() {
  const { generateNoteEditor } = await import(
    pathToFileURL(path.join(__dirname, "scripts", "generate-note-editor.mts")).href
  );
  await generateNoteEditor();
  if (process.env.NODE_ENV === "production") return;
  let rebuild = Promise.resolve();
  fs.watch(
    path.join(__dirname, "src", "features", "notes", "live-editor"),
    { persistent: false },
    (_event, filename) => {
      if (!filename || /\.test\.ts$/.test(String(filename))) return;
      rebuild = rebuild
        .then(generateNoteEditor)
        .then(() => undefined)
        .catch((error) => console.error("Could not rebuild the note editor:", error));
    },
  );
}

module.exports = Promise.all([
  generateMobileThirdPartyLicenses(),
  prepareStreamScripts(),
  prepareNoteEditor(),
]).then(() =>
  withUniwindConfig(config, {
    cssEntryFile: "./global.css",
    extraThemes,
    polyfills: { rem: 14 },
  }),
);
