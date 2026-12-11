import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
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

interface BabelNode {
  readonly name?: string;
  readonly loc?: { readonly start: { readonly line: number } } | null;
}
type Visit = (path: { readonly node: BabelNode }) => void;
const babel = NodeModule.createRequire(import.meta.url)("@babel/core") as {
  parseSync: (code: string, options: Record<string, unknown>) => object | null;
  traverse: (ast: object, visitors: Record<string, Visit>) => void;
};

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

/**
 * Lines whose code names FlatList: an import, a type, a member or a JSX tag. The file is parsed, so
 * comments and strings that mention it (for example to say what a LegendList replaced) do not count.
 */
function flatListUsages(source: string, filename: string): number[] {
  if (!source.includes("FlatList")) return [];
  const ast = babel.parseSync(source, {
    filename,
    babelrc: false,
    configFile: false,
    parserOpts: {
      plugins: /\.[jt]sx$/.test(filename) ? ["typescript", "jsx"] : ["typescript"],
    },
  });
  if (ast === null) throw new Error(`could not parse ${filename}`);
  const lines = new Set<number>();
  const visit: Visit = ({ node }) => {
    if (node.name === "FlatList" && node.loc) lines.add(node.loc.start.line);
  };
  babel.traverse(ast, { Identifier: visit, JSXIdentifier: visit });
  return [...lines].sort((a, b) => a - b);
}

describe("LegendList guard", () => {
  it("finds FlatList in imports, types and JSX but not in comments or strings", () => {
    const source = [
      "// FlatList clones this marker",
      'const note = "a /* FlatList */ in a string";',
      'import { FlatList, View } from "react-native";',
      "const ref = useRef<FlatList<Row>>(null);",
      "export const list = <FlatList data={rows} />;",
      "const label = `FlatList ${note}`;",
      "/* the FlatList rows did */",
    ].join("\n");
    expect(flatListUsages(source, "probe.tsx")).toEqual([3, 4, 5]);
  });

  it("leaves no production FlatList in apps/mobile/src", () => {
    const offenders = productionFiles(SOURCE_ROOT).flatMap((file) => {
      const source = NodeFS.readFileSync(NodePath.join(SOURCE_ROOT, file), "utf8");
      const lines = flatListUsages(source, file);
      return lines.length > 0 ? [file + ":" + lines.join(",")] : [];
    });
    expect(offenders).toEqual([]);
  });
});
