import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, readdir, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, describe, it } from "node:test";
import { generateThirdPartyLicenseManifest, renderThirdPartyNotices, type ThirdPartyLicenseEntry } from "./third-party-licenses.ts";
import { chooseSpdxLicenses, collectCargoNotices, collectGoNotices } from "./third-party-notices.ts";

const configFile = join(import.meta.dirname, "../../third-party-licenses.config.json");
const dir = await mkdtemp(join(tmpdir(), "goat2-notices-"));
after(() => rm(dir, { recursive: true, force: true }));
const file = async (path: string, text: string) => {
  await mkdir(dirname(join(dir, path)), { recursive: true });
  await writeFile(join(dir, path), text);
  return join(dir, path);
};
const entry = (name: string, noticeText: string, over: Partial<ThirdPartyLicenseEntry> = {}): ThirdPartyLicenseEntry =>
  ({ bundles: ["host"], kind: "package", license: "MIT", name, noticeText, sourceUrl: null, version: "1.0.0", ...over });

describe("THIRD-PARTY-NOTICES.txt", () => {
  it("prints each license text once, names every package under it and does not depend on input order", () => {
    const entries = [entry("zeta", "Same text\r\n"), entry("alpha", "Same text"), entry("beta", "Other text", { sourceUrl: "https://example.com/beta", version: null })];
    const text = renderThirdPartyNotices(entries);
    assert.equal(text, renderThirdPartyNotices([...entries].reverse()));
    assert.equal(text.split("Same text").length, 2);
    assert.ok(text.indexOf("alpha 1.0.0 (MIT)") < text.indexOf("zeta 1.0.0 (MIT)"));
    assert.ok(text.indexOf("zeta 1.0.0 (MIT)") < text.indexOf("Same text"));
    assert.match(text, /^beta \(MIT\) https:\/\/example\.com\/beta$/mu);
    assert.doesNotMatch(text, /\r|[ \t]$/mu);
    assert.ok(text.endsWith("\n") && !text.endsWith("\n\n"));
  });

  it("refuses to print an empty list", () => {
    assert.throws(() => renderThirdPartyNotices([]), /no third-party/iu);
  });
});

describe("Office viewer notices", () => {
  // The engines and fonts of the Office viewer pack, and the small font set that stays in the app.
  it("carries every licence text the packages ship", async () => {
    const web = join(import.meta.dirname, "../../apps/web");
    const { entries } = await generateThirdPartyLicenseManifest({
      configFile, bundleName: "web", packageManifests: [{ bundle: "web", path: join(web, "package.json") }],
    });
    const fonts = await realpath(join(web, "node_modules/@betteroffice/fonts"));
    const folders = {
      "@betteroffice/docx": join(web, "node_modules/@betteroffice/docx"),
      "@betteroffice/xlsx": join(web, "node_modules/@betteroffice/xlsx"),
      "@betteroffice/pptx": join(web, "node_modules/@betteroffice/pptx"),
      "@betteroffice/fonts": fonts,
      "@betteroffice/fonts-latin": join(dirname(fonts), "fonts-latin"),
      "@betteroffice/fonts-cjk": join(web, "node_modules/@betteroffice/fonts-cjk"),
    };
    for (const [name, folder] of Object.entries(folders)) {
      const notice = entries.find((entry) => entry.name === name)?.noticeText ?? "";
      const files = await readdir(join(folder, "LICENSES"));
      assert.ok(files.length > 0, name);
      for (const file of [...files.map((entry) => join("LICENSES", entry)), "LICENSE"]) {
        assert.ok(notice.includes((await readFile(join(folder, file), "utf8")).trim()), `${name} is missing ${file}`);
      }
    }
  });
});

describe("Cargo notices", () => {
  const pkg = (name: string, over: Record<string, unknown> = {}) => ({
    id: name, name, version: "1.0.0", source: "registry+https://github.com/rust-lang/crates.io-index", license: "MIT OR Apache-2.0",
    license_file: null, authors: [], repository: "https://example.com/" + name, manifest_path: join(dir, "cargo", name, "Cargo.toml"), ...over,
  });
  const dep = (id: string, kind: string | null = null) => ({ pkg: id, dep_kinds: [{ kind, target: null }] });
  const metadata = (packages: unknown[], nodes: unknown[]) => async (command: string, args: readonly string[]) => {
    assert.equal(command, "cargo");
    assert.ok(args.includes("--locked"));
    return JSON.stringify({ packages, resolve: { nodes } });
  };

  it("lists what the shipped crates link, through workspace crates, without dev and build dependencies", async () => {
    for (const name of ["linked", "deep"]) await file("cargo/" + name + "/LICENSE-MIT", name + " license");
    await file("cargo/deep/NOTICE", "deep notice");
    const entries = await collectCargoNotices({
      configFile, repoRoot: dir, roots: ["app"],
      run: metadata(
        [pkg("app", { source: null }), pkg("inner", { source: null }), pkg("linked"), pkg("deep"), pkg("dev-only"), pkg("build-only"), pkg("elsewhere")],
        [{ id: "app", deps: [dep("inner"), dep("dev-only", "dev"), dep("build-only", "build")] }, { id: "inner", deps: [dep("linked")] }, { id: "linked", deps: [dep("deep")] },
          { id: "deep", deps: [] }, { id: "dev-only", deps: [] }, { id: "build-only", deps: [] }, { id: "elsewhere", deps: [] }],
      ),
    });
    assert.deepEqual(entries.map((e) => e.name).sort(), ["deep", "linked"]);
    const deep = entries.find((e) => e.name === "deep");
    assert.match(deep?.noticeText ?? "", /deep license[\s\S]*deep notice/u);
    assert.equal(deep?.sourceUrl, "https://example.com/deep");
  });

  it("writes out the declared license of a crate that ships no text, and fails on one it cannot", async () => {
    await mkdir(join(dir, "cargo/bare"), { recursive: true });
    const collect = (over: Record<string, unknown>) =>
      collectCargoNotices({
        configFile, repoRoot: dir, roots: ["app"],
        run: metadata([pkg("app", { source: null }), pkg("bare", over)], [{ id: "app", deps: [dep("bare")] }, { id: "bare", deps: [] }]),
      });
    const [mit] = await collect({ authors: ["Ada <ada@example.com>"] });
    assert.match(mit?.noticeText ?? "", /Copyright \(c\) Ada[\s\S]*Permission is hereby granted/u);
    assert.doesNotMatch(mit?.noticeText ?? "", /ada@example\.com/u, "no personal addresses");
    assert.match((await collect({ license: "MPL-2.0" }))[0]?.noticeText ?? "", /Mozilla Public License/u);
    await assert.rejects(() => collect({ license: "LicenseRef-Secret" }), /bare@1\.0\.0/u);
    await assert.rejects(() => collect({ license: null }), /bare@1\.0\.0/u);
  });

  it("fails when a shipped crate is not in the workspace", async () => {
    await assert.rejects(() => collectCargoNotices({ configFile, repoRoot: dir, roots: ["gone"], run: metadata([], []) }), /gone/u);
  });

  it("keeps the licenses of code a crate carries in its folders, also when the crate ships none of its own", async () => {
    await file("cargo/wrapper/engine/LICENSE", "Engine license");
    await file("cargo/wrapper/src/tables/LICENSE-UNICODE", "Unicode license");
    await file("cargo/wrapper/licenses/zlib.txt", "Zlib license");
    await file("cargo/wrapper/THIRDPARTYNOTICES", "Vendor notices");
    for (const path of ["tests/LICENSE", "benches/data/LICENSE", "node_modules/x/LICENSE", "src/license.rs", "src/notice.h"]) await file("cargo/wrapper/" + path, "NOT SHIPPED");
    const collect = async () =>
      (await collectCargoNotices({
        configFile, repoRoot: dir, roots: ["app"],
        run: metadata([pkg("app", { source: null }), pkg("wrapper", { license: "MIT" })], [{ id: "app", deps: [dep("wrapper")] }, { id: "wrapper", deps: [] }]),
      }))[0]?.noticeText ?? "";
    const text = await collect();
    for (const part of ["Engine license", "Unicode license", "Zlib license", "Vendor notices"]) assert.ok(text.includes(part), part);
    assert.match(text, /Permission is hereby granted/u, "the crate's own declared license is still there");
    assert.doesNotMatch(text, /NOT SHIPPED/u);
    await file("cargo/wrapper/LICENSE", "Wrapper license");
    const own = await collect();
    assert.ok(own.startsWith("Wrapper license") && own.includes("Engine license"));
    assert.doesNotMatch(own, /Permission is hereby granted/u);
  });

  it("fails when no shipped crate is found", async () => {
    await assert.rejects(() => collectCargoNotices({ configFile, repoRoot: dir, roots: ["gone"], run: metadata([], []) }), /gone/u);
  });

  it("picks one side of OR and every side of AND", () => {
    const known = new Set(["MIT", "Apache-2.0", "BSD-3-Clause"]);
    assert.deepEqual(chooseSpdxLicenses("Zlib OR Apache-2.0 OR MIT", known), ["MIT"]);
    assert.deepEqual(chooseSpdxLicenses("MIT/Apache-2.0", known), ["MIT"]);
    assert.deepEqual(chooseSpdxLicenses("Apache-2.0 AND BSD-3-Clause", known), ["Apache-2.0", "BSD-3-Clause"]);
    assert.deepEqual(chooseSpdxLicenses("(MIT OR Zlib) AND Apache-2.0", known), ["MIT", "Apache-2.0"]);
    assert.equal(chooseSpdxLicenses("MIT AND Zlib", known), null);
    assert.equal(chooseSpdxLicenses("Apache-2.0 WITH LLVM-exception", known), null);
    assert.equal(chooseSpdxLicenses("", known), null);
  });
});

describe("Go notices", () => {
  it("lists the modules linked on any platform, once, and fails on one without a license", async () => {
    await file("go/x/LICENSE", "x license");
    await file("go/only-windows/LICENSE", "w license");
    const systems: string[] = [];
    const run = (extra = "") => async (command: string, args: readonly string[], options?: { readonly env?: Readonly<Record<string, string>> }) => {
      assert.equal(command, "go");
      assert.ok(args.includes("-deps") && args.includes("-mod=readonly"));
      const goos = options?.env?.["GOOS"] ?? "";
      systems.push(goos);
      const packages: unknown[] = [
        { ImportPath: "fmt", Standard: true },
        { ImportPath: "example.com/pen", Module: { Path: "example.com/pen", Main: true, Dir: dir } },
        { ImportPath: "example.com/x/a", Module: { Path: "example.com/x", Version: "v1.0.0", Dir: join(dir, "go/x") } },
        { ImportPath: "example.com/x/b", Module: { Path: "example.com/x", Version: "v1.0.0", Dir: join(dir, "go/x") } },
      ];
      if (goos === "windows") packages.push({ ImportPath: "example.com/w", Module: { Path: "example.com/w", Version: "v2.0.0", Dir: join(dir, "go/only-windows") } });
      return packages.map((p) => JSON.stringify(p, null, 2)).join("\n") + extra;
    };
    const entries = await collectGoNotices({ repoRoot: dir, run: run() });
    assert.deepEqual(entries.map((e) => [e.name, e.version, e.noticeText]), [["example.com/w", "v2.0.0", "w license"], ["example.com/x", "v1.0.0", "x license"]]);
    assert.deepEqual([...new Set(systems)].sort(), ["darwin", "linux", "windows"]);
    await mkdir(join(dir, "go/none"), { recursive: true });
    const none = "\n" + JSON.stringify({ ImportPath: "n", Module: { Path: "example.com/n", Version: "v1.0.0", Dir: join(dir, "go/none") } });
    await assert.rejects(() => collectGoNotices({ repoRoot: dir, run: run(none) }), /example\.com\/n/u);
  });
});
