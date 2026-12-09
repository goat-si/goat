import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const scriptDirectory = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const appDirectory = NodePath.resolve(scriptDirectory, "..");
const repositoryRoot = NodePath.resolve(appDirectory, "../..");
const outputDirectory = NodePath.join(appDirectory, "assets/context-chip-icons");
const generatedModulePath = NodePath.join(appDirectory, "src/lib/contextChipIcons.generated.ts");

const requireFromWeb = NodeModule.createRequire(
  NodePath.join(repositoryRoot, "apps/web/package.json"),
);
const requireFromScripts = NodeModule.createRequire(
  NodePath.join(repositoryRoot, "scripts/package.json"),
);
const sharp = requireFromScripts("sharp");
const lucideIconsDirectory = NodePath.join(
  NodePath.dirname(requireFromWeb.resolve("lucide-react/package.json")),
  "dist/esm/icons",
);
// Web sources import siblings without an extension, which Vite resolves but Node's type stripping
// does not, so spell out `.ts` for relative imports made from a TypeScript module.
NodeModule.registerHooks({
  resolve(specifier, context, nextResolve) {
    if (
      context.parentURL?.endsWith(".ts") &&
      specifier.startsWith(".") &&
      !specifier.endsWith(".ts")
    ) {
      return nextResolve(`${specifier}.ts`, context);
    }
    return nextResolve(specifier, context);
  },
});
const { SKILL_CHIP_ICON_SVG: skillSvg } = await import(
  NodeURL.pathToFileURL(
    NodePath.join(repositoryRoot, "apps/web/src/components/composerInlineChip.ts"),
  ).href
);

if (typeof skillSvg !== "string" || !skillSvg.startsWith("<svg")) {
  throw new Error(
    "SKILL_CHIP_ICON_SVG from apps/web/src/components/composerInlineChip.ts is not SVG markup",
  );
}

const lucideIcons = [
  "circle-dashed",
  "film",
  "git-merge",
  "git-pull-request-arrow",
  "git-pull-request-closed",
  "git-pull-request-draft",
  "image",
  "message-circle",
  "messages-square",
  "mouse-pointer-click",
  "terminal",
];

// Bespoke 24x24 surface use marks matching apps/web/src/components/icons/SurfaceUseIcons.tsx.
const customSurfaceIcons = {
  monitor: `<svg viewBox="0 0 24 24" fill="none"><rect x="2.25" y="3.25" width="19.5" height="13.25" rx="3" fill="currentColor" fill-opacity="0.09" stroke="currentColor" stroke-width="1.75" stroke-linejoin="round"/><path d="M10.1 16.5V18.35C10.1 19.35 9.2 20.15 8 20.25H16C14.8 20.15 13.9 19.35 13.9 18.35V16.5Z" fill="currentColor"/><line x1="7.75" y1="20.4" x2="16.25" y2="20.4" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/><path d="M9.75 6.8L15.1 10.05C15.42 10.25 15.32 10.74 14.95 10.81L12.78 11.22L13.68 12.88C13.85 13.2 13.73 13.6 13.41 13.77C13.09 13.94 12.69 13.82 12.52 13.5L11.62 11.84L10.16 13.26C9.89 13.52 9.45 13.33 9.45 12.96V7.16C9.45 6.82 9.46 6.62 9.75 6.8Z" fill="currentColor"/></svg>`,
  smartphone: `<svg viewBox="0 0 24 24" fill="none"><rect x="5.75" y="2.25" width="12.5" height="19.5" rx="3" fill="currentColor" fill-opacity="0.09" stroke="currentColor" stroke-width="1.75" stroke-linejoin="round"/><line x1="10.25" y1="5.25" x2="13.75" y2="5.25" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/><circle cx="12" cy="12" r="3.1" stroke="currentColor" stroke-width="1.45"/><circle cx="12" cy="12" r="1.35" fill="currentColor"/><line x1="9.75" y1="18.75" x2="14.25" y2="18.75" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>`,
  globe: `<svg viewBox="0 0 24 24" fill="none"><rect x="2.5" y="3.25" width="19" height="17.5" rx="3" fill="currentColor" fill-opacity="0.09" stroke="currentColor" stroke-width="1.75" stroke-linejoin="round"/><line x1="2.5" y1="8.25" x2="21.5" y2="8.25" stroke="currentColor" stroke-width="1.65"/><circle cx="5.75" cy="5.75" r="0.85" fill="currentColor"/><circle cx="8.35" cy="5.75" r="0.85" fill="currentColor"/><line x1="11.25" y1="5.75" x2="18.25" y2="5.75" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/><circle cx="12" cy="14.4" r="3.75" stroke="currentColor" stroke-width="1.45"/><ellipse cx="12" cy="14.4" rx="1.65" ry="3.75" stroke="currentColor" stroke-width="1.3"/><line x1="8.35" y1="14.4" x2="15.65" y2="14.4" stroke="currentColor" stroke-width="1.3"/></svg>`,
};

async function lucideSvg(name) {
  const module = await import(
    NodeURL.pathToFileURL(NodePath.join(lucideIconsDirectory, `${name}.js`)).href
  );
  const body = module.__iconNode
    .map(([tag, { key: _key, ...attributes }]) => {
      const attributeText = Object.entries(attributes)
        .map(([attribute, value]) => `${attribute}="${value}"`)
        .join(" ");
      return `<${tag} ${attributeText}/>`;
    })
    .join("");
  return `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${body}</svg>`;
}

async function renderIcon(token, svg) {
  const sized = svg
    .replace(/^<svg[^>]*?>/, (tag) =>
      tag
        .replace(/ (?:width|height)="[^"]*"/g, "")
        .replace("<svg ", '<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" '),
    )
    .replaceAll("currentColor", "#ffffff");
  await sharp(Buffer.from(sized), { density: 72 * (64 / 24) })
    .resize(64, 64)
    .png()
    .toFile(NodePath.join(outputDirectory, `${token}.png`));
}

NodeFS.rmSync(outputDirectory, { recursive: true, force: true });
NodeFS.mkdirSync(outputDirectory, { recursive: true });

for (const name of lucideIcons) {
  await renderIcon(name, await lucideSvg(name));
}
for (const [token, svg] of Object.entries(customSurfaceIcons)) {
  await renderIcon(token, svg);
}
await renderIcon("skill", skillSvg);

const tokens = [...lucideIcons, ...Object.keys(customSurfaceIcons), "skill"].sort();
const generatedSource = `import type { ImageSourcePropType } from "react-native";\n\nexport const CONTEXT_CHIP_ICON_SOURCES = {\n${tokens
  .map(
    (token) =>
      `  ${/^\w+$/.test(token) ? token : `"${token}"`}: require("../../assets/context-chip-icons/${token}.png"),`,
  )
  .join("\n")}\n} as const satisfies Readonly<Record<string, ImageSourcePropType>>;\n`;
NodeFS.writeFileSync(generatedModulePath, generatedSource);
