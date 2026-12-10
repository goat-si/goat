import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

const mobileRoot = __dirname;
const requireFromMobile = NodeModule.createRequire(NodePath.join(mobileRoot, "package.json"));

interface MetroTransformOptionsResult {
  readonly transform?: {
    readonly experimentalImportSupport?: boolean;
    readonly inlineRequires?: boolean;
  };
}

interface MetroConfigLike {
  readonly resolver?: {
    readonly resolveRequest?: (
      context: {
        readonly originModulePath: string;
        readonly resolveRequest: () => { readonly type: string; readonly filePath?: string };
      },
      moduleName: string,
      platform: string,
    ) => { readonly type: string; readonly filePath?: string };
  };
  readonly transformer?: {
    readonly getTransformOptions?: (
      entryPoints: ReadonlyArray<string>,
      options: { readonly dev: boolean; readonly hot: boolean; readonly platform: string },
      getDependenciesOf: (path: string) => Promise<Array<string>>,
    ) => Promise<MetroTransformOptionsResult>;
  };
}

describe("metro.config.js", () => {
  it("does not override getTransformOptions with inlineRequires or disabled experimentalImportSupport", async () => {
    const source = NodeFS.readFileSync(NodePath.join(mobileRoot, "metro.config.js"), "utf8");
    expect(source).not.toMatch(/\bgetTransformOptions\b/);
    expect(source).not.toMatch(/\binlineRequires\s*:\s*true\b/);
    expect(source).not.toMatch(/\bexperimentalImportSupport\s*:\s*false\b/);

    const config: MetroConfigLike = await Promise.resolve(requireFromMobile("./metro.config.js"));
    const getTransformOptions = config.transformer?.getTransformOptions;
    if (getTransformOptions) {
      const result = await getTransformOptions(
        [],
        { dev: false, hot: false, platform: "ios" },
        async () => [],
      );
      expect(result.transform?.inlineRequires).not.toBe(true);
      expect(result.transform?.experimentalImportSupport).not.toBe(false);
    }
  });

  it("hands redirected workspace modules to their stand-ins, except inside the stand-in", async () => {
    const config: MetroConfigLike = await Promise.resolve(requireFromMobile("./metro.config.js"));
    const resolveRequest = config.resolver?.resolveRequest;
    if (resolveRequest === undefined) throw new Error("metro.config.js has no resolveRequest");
    const workspaceRoot = NodePath.resolve(mobileRoot, "../..");
    const redirects = requireFromMobile("./startup-module-redirects.js") as Record<string, string>;
    expect(Object.keys(redirects).length).toBeGreaterThan(0);
    for (const [from, to] of Object.entries(redirects)) {
      const original = NodePath.join(workspaceRoot, from);
      const standIn = NodePath.join(workspaceRoot, to);
      expect(NodeFS.existsSync(original), from).toBe(true);
      expect(NodeFS.existsSync(standIn), to).toBe(true);
      const resolveFrom = (originModulePath: string) =>
        resolveRequest(
          { originModulePath, resolveRequest: () => ({ type: "sourceFile", filePath: original }) },
          "./original",
          "ios",
        );
      expect(resolveFrom(NodePath.join(NodePath.dirname(original), "importer.ts"))).toEqual({
        type: "sourceFile",
        filePath: standIn,
      });
      expect(resolveFrom(standIn)).toEqual({ type: "sourceFile", filePath: original });
    }
  });
});
