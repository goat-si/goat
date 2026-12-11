import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

/**
 * Every production list in apps/mobile/src renders through LegendList, which mounts only the rows on
 * screen and reuses their containers while scrolling. React Native's FlatList keeps whole windows of
 * rows mounted and was replaced surface by surface (Mobile-Opt-6, Mobile-Opt-8). A new FlatList, by
 * import, type or JSX, fails here; tests and their harnesses may still stand one in.
 */

const SOURCE_ROOT = NodePath.resolve(__dirname);
const SOURCE_FILE = /\.(ts|tsx|js|jsx|mjs)$/;

function isTestFile(relativePath: string): boolean {
  return (
    /\.test\.[cm]?[jt]sx?$/.test(relativePath) ||
    relativePath.endsWith(".d.ts") ||
    relativePath.split("/").some((part) => part === "__tests__" || part === "testing") ||
    /TestHarness\.[jt]sx?$/.test(relativePath)
  );
}

function productionFiles(directory: string): string[] {
  return NodeFS.readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const path = NodePath.join(directory, entry.name);
    if (entry.isDirectory()) return entry.name === "node_modules" ? [] : productionFiles(path);
    const relativePath = NodePath.relative(SOURCE_ROOT, path).split(NodePath.sep).join("/");
    return SOURCE_FILE.test(entry.name) && !isTestFile(relativePath) ? [relativePath] : [];
  });
}

/** Comments may name FlatList (for example to say what a LegendList replaced); code may not. */
function withoutComments(source: string): string {
  // Block comments keep their line breaks, so the reported lines match the file.
  return source
    .replace(/\/\*[\s\S]*?\*\//g, (comment) => comment.replace(/[^\n]/g, ""))
    .replace(/(^|[^:"'\x60])\/\/.*$/gm, "$1");
}

function flatListUsages(source: string): number[] {
  return withoutComments(source)
    .split("\n")
    .flatMap((line, index) => (/\bFlatList\b/.test(line) ? [index + 1] : []));
}

describe("LegendList guard", () => {
  it("finds FlatList in imports, types and JSX but not in comments", () => {
    const source = [
      "// FlatList clones this marker",
      "/* the FlatList rows did */",
      'import { FlatList, View } from "react-native";',
      "const ref = useRef<FlatList<Row>>(null);",
      "return <FlatList data={rows} />;",
    ].join("\n");
    expect(flatListUsages(source)).toEqual([3, 4, 5]);
  });

  it("leaves no production FlatList in apps/mobile/src", () => {
    const offenders = productionFiles(SOURCE_ROOT).flatMap((file) => {
      const lines = flatListUsages(NodeFS.readFileSync(NodePath.join(SOURCE_ROOT, file), "utf8"));
      return lines.length > 0 ? [file + ":" + lines.join(",")] : [];
    });
    expect(offenders).toEqual([]);
  });
});
