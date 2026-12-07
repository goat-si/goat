import test from "node:test";
import assert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import {
  checkCatalogLayout,
  compareCatalogs,
  domainOf,
  fixCatalogLayout,
  parseDomainFile,
  planDomains,
  readWebCatalog,
  renderAggregator,
  renderDomainFile,
} from "./web-i18n-layout.ts";

const LOCALES = ["en", "ko"] as const;

function withCatalogs(files: Record<string, string>, run: (dir: string) => void): void {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "web-i18n-layout-"));
  try {
    for (const [name, text] of Object.entries(files)) {
      NodeFS.mkdirSync(NodePath.dirname(NodePath.join(dir, name)), { recursive: true });
      NodeFS.writeFileSync(NodePath.join(dir, name), text);
    }
    run(dir);
  } finally {
    NodeFS.rmSync(dir, { recursive: true, force: true });
  }
}

/** A valid two-language layout: domains a, a.b (a subgroup) and c. */
function validLayout(): Record<string, string> {
  const en = { a: { "a.one": "One", "a.x.y": "Deep" }, "a.b": { "a.b.one": "AB" }, c: { "c.one": "C {n}" } };
  const ko = { a: { "a.one": "하나", "a.x.y": "깊이" }, "a.b": { "a.b.one": "에이비" }, c: { "c.one": "씨 {n}" } };
  const files: Record<string, string> = {};
  for (const [locale, domains] of [["en", en], ["ko", ko]] as const) {
    for (const [domain, entries] of Object.entries(domains)) files[locale + "/" + domain + ".json"] = renderDomainFile(entries);
    files[locale + ".ts"] = renderAggregator(locale, Object.keys(domains));
  }
  return files;
}

test("a key belongs to its longest dotted prefix; a split keeps big settings subgroups apart", () => {
  assert.equal(domainOf("settings.memory.title", ["settings", "settings.memory"]), "settings.memory");
  assert.equal(domainOf("settings.lead.title", ["settings", "settings.memory"]), "settings");
  assert.equal(domainOf("settingsX.title", ["settings"]), null);
  assert.equal(domainOf("other.title", ["settings"]), null);
  const keys = [...Array.from({ length: 10 }, (_, i) => "settings.big.k" + i), "settings.small.k", "settings.top", "nav.home"];
  assert.deepEqual(planDomains(keys), ["nav", "settings", "settings.big"]);
});

test("the parser keeps duplicate keys, escaped spellings included, and rejects anything but a flat string map", () => {
  assert.deepEqual(parseDomainFile('{\n  "a.b": "x",\n  "a.b": "y"\n}\n').duplicates, ["a.b"]);
  assert.deepEqual(parseDomainFile('{"a.b":"x","a\\u002eb":"y"}').duplicates, ["a.b"]);
  assert.equal(parseDomainFile('{"a.b": "say \\"hi\\""}').entries["a.b"], 'say "hi"');
  for (const bad of ['{"a.b": 1}', '{"a.b": {"c": "d"}}', '{"a.b": "x",}', '{"a.b": "x"} {}', '["a.b"]']) {
    assert.throws(() => parseDomainFile(bad), Error, bad);
  }
});

test("a valid layout passes and merges to every key", () => {
  withCatalogs(validLayout(), (dir) => {
    const report = checkCatalogLayout(dir, LOCALES);
    assert.deepEqual(report.problems, []);
    assert.deepEqual(report.catalogs.get("en"), { "a.one": "One", "a.x.y": "Deep", "a.b.one": "AB", "c.one": "C {n}" });
    assert.deepEqual(readWebCatalog(dir, "ko"), report.catalogs.get("ko"));
  });
});

test("misplaced, duplicated, colliding, unsorted, unmatched and unlisted keys are each reported", () => {
  const cases: Array<readonly [string, (files: Record<string, string>) => void, RegExp]> = [
    ["misplaced", (f) => { f["en/a.json"] = renderDomainFile({ "a.one": "One", "a.x.y": "Deep", "a.b.two": "AB2" }); }, /en a\.b\.two is in a\.json, belongs in a\.b\.json/],
    ["duplicate", (f) => { f["en/c.json"] = '{\n  "c.one": "C {n}",\n  "c.one": "C {n}"\n}\n'; }, /duplicate en c\.one in .*en\/c\.json/],
    ["escaped duplicate", (f) => { f["en/c.json"] = '{\n  "c.one": "C {n}",\n  "c\\u002eone": "C {n}"\n}\n'; }, /duplicate en c\.one/],
    ["unsorted", (f) => { f["en/a.json"] = '{\n  "a.x.y": "Deep",\n  "a.one": "One"\n}\n'; }, /en\/a\.json is not canonical/],
    ["no final newline", (f) => { f["en/a.json"] = renderDomainFile({ "a.one": "One", "a.x.y": "Deep" }).trimEnd(); }, /not canonical/],
    ["unknown domain", (f) => { f["en/c.json"] = renderDomainFile({ "c.one": "C {n}", "d.one": "D" }); }, /en d\.one is in c\.json, belongs in d\.json/],
    ["file without English", (f) => { f["ko/z.json"] = renderDomainFile({ "z.one": "Z" }); }, /ko\/z\.json has no English counterpart/],
    ["missing locale file", (f) => { delete f["ko/c.json"]; }, /no .*ko\/c\.json/],
    ["stale aggregator", (f) => { f["ko.ts"] = renderAggregator("ko", ["a", "c"]); }, /ko\.ts does not import exactly the files in ko\//],
    ["legacy single file", (f) => { f["ko.json"] = "{}\n"; }, /ko\.json is a single-file catalog/],
    ["unknown language", (f) => { f["xx.ts"] = ""; }, /xx\.ts is not a language/],
    ["nested value", (f) => { f["en/c.json"] = '{\n  "c.one": {\n    "x": "y"\n  }\n}\n'; }, /en\/c\.json is not a flat JSON object of strings/],
  ];
  for (const [name, mutate, expected] of cases) {
    const files = validLayout();
    mutate(files);
    withCatalogs(files, (dir) => {
      const problems = checkCatalogLayout(dir, LOCALES).problems;
      assert.ok(problems.some((problem) => expected.test(problem)), name + ": " + JSON.stringify(problems));
    });
  }
});

test("a key in two files of one language is reported as a collision", () => {
  const files = validLayout();
  files["en/a.json"] = renderDomainFile({ "a.one": "One", "a.x.y": "Deep", "a.b.one": "AB" });
  withCatalogs(files, (dir) => {
    const problems = checkCatalogLayout(dir, LOCALES).problems;
    assert.ok(problems.some((problem) => /en a\.b\.one is in both a\.json and a\.b\.json/.test(problem)), JSON.stringify(problems));
  });
});

test("--fix-layout splits a legacy single-file catalog losslessly and is idempotent", () => {
  const legacy = { "a.x.y": "Deep", "c.one": "C {n}", "a.one": "One", "a.b.one": "AB" };
  withCatalogs({ "en.json": JSON.stringify(legacy, null, 2) + "\n", "ko.json": JSON.stringify({ "a.one": "하나", "c.one": "씨 {n}", "a.b.one": "에이비", "a.x.y": "깊이" }) }, (dir) => {
    fixCatalogLayout(dir, LOCALES);
    assert.deepEqual(checkCatalogLayout(dir, LOCALES).problems, []);
    assert.deepEqual(NodeFS.readdirSync(NodePath.join(dir, "en")).sort(), ["a.json", "c.json"]);
    const comparison = compareCatalogs("en", legacy, readWebCatalog(dir, "en") ?? {});
    assert.deepEqual([comparison.missing, comparison.extra, comparison.changed], [[], [], []]);
    assert.deepEqual(fixCatalogLayout(dir, LOCALES), []);
  });
});

test("--fix-layout moves a misplaced key and drops an emptied file without changing any value", () => {
  const files = validLayout();
  files["en/c.json"] = renderDomainFile({ "c.one": "C {n}", "a.b.two": "AB2" });
  files["ko/a.b.json"] = renderDomainFile({ "a.b.one": "에이비", "c.one": "씨 {n}" });
  delete files["ko/c.json"];
  withCatalogs(files, (dir) => {
    const before = { en: readWebCatalog(dir, "en"), ko: readWebCatalog(dir, "ko") };
    fixCatalogLayout(dir, LOCALES);
    assert.deepEqual(checkCatalogLayout(dir, LOCALES).problems.filter((p) => !/missing|no .*ko\//.test(p)), []);
    assert.deepEqual(readWebCatalog(dir, "en"), before.en);
    assert.deepEqual(readWebCatalog(dir, "ko"), before.ko);
    assert.deepEqual(JSON.parse(NodeFS.readFileSync(NodePath.join(dir, "en/a.b.json"), "utf8")), { "a.b.one": "AB", "a.b.two": "AB2" });
  });
});

test("--fix-layout refuses duplicates and conflicting values and writes nothing", () => {
  for (const extra of [
    { "en/c.json": '{\n  "c.one": "C {n}",\n  "c.one": "Other"\n}\n' },
    { "en.json": JSON.stringify({ "c.one": "Different" }) },
  ]) {
    const files = { ...validLayout(), ...extra };
    withCatalogs(files, (dir) => {
      const snapshot = (): string[] =>
        NodeFS.readdirSync(dir, { recursive: true, encoding: "utf8" }).sort().map((name) => {
          const full = NodePath.join(dir, name);
          return name + "=" + (NodeFS.statSync(full).isFile() ? NodeFS.readFileSync(full, "utf8") : "");
        });
      const before = snapshot();
      assert.throws(() => fixCatalogLayout(dir, LOCALES), /not fixing the catalog layout/);
      assert.deepEqual(snapshot(), before);
    });
  }
});

test("a comparison lists every missing, extra and changed key", () => {
  const result = compareCatalogs("de", { "a.one": "1", "a.two": "2", "a.three": "3" }, { "a.one": "1", "a.two": "zwei", "a.four": "4" });
  assert.deepEqual([result.missing, result.extra, result.changed], [["a.three"], ["a.four"], ["a.two"]]);
});

test("a key named __proto__ is refused by --fix-layout, which writes nothing, and reported by the check", () => {
  const files = { ...validLayout(), "en.json": '{\n  "__proto__": "preserve me",\n  "a.one": "One"\n}\n' };
  withCatalogs(files, (dir) => {
    assert.throws(() => fixCatalogLayout(dir, LOCALES), /"__proto__" in en\.json is not a catalog key/);
    assert.ok(NodeFS.existsSync(NodePath.join(dir, "en.json")));
  });
  const nested = validLayout();
  nested["en/a.json"] = '{\n  "__proto__": "x",\n  "a.one": "One",\n  "a.x.y": "Deep"\n}\n';
  withCatalogs(nested, (dir) => {
    const report = checkCatalogLayout(dir, LOCALES);
    assert.ok(report.problems.some((p) => /"__proto__" in .*en\/a\.json is not a catalog key/.test(p)), JSON.stringify(report.problems));
    assert.equal(Object.hasOwn(readWebCatalog(dir, "en") ?? {}, "__proto__"), true);
  });
});

test("English's files are the domain registry: a stray domain file in another language never repartitions English", () => {
  const files = validLayout();
  files["en/a.json"] = renderDomainFile({ "a.one": "One", "a.x.y": "Deep", "a.b.one": "AB" });
  delete files["en/a.b.json"];
  files["en.ts"] = renderAggregator("en", ["a", "c"]);
  files["ko/a.json"] = renderDomainFile({ "a.one": "하나", "a.x.y": "깊이" });
  files["ko/a.b.json"] = renderDomainFile({ "a.b.one": "에이비" });
  withCatalogs(files, (dir) => {
    const before = { en: readWebCatalog(dir, "en"), ko: readWebCatalog(dir, "ko") };
    fixCatalogLayout(dir, LOCALES);
    assert.deepEqual(checkCatalogLayout(dir, LOCALES).problems, []);
    assert.deepEqual(NodeFS.readdirSync(NodePath.join(dir, "en")).sort(), ["a.json", "c.json"]);
    assert.deepEqual(NodeFS.readdirSync(NodePath.join(dir, "ko")).sort(), ["a.json", "c.json"]);
    assert.deepEqual(readWebCatalog(dir, "en"), before.en);
    assert.deepEqual(readWebCatalog(dir, "ko"), before.ko);
  });
});

test("--fix-layout refuses a non-English key no English domain holds", () => {
  const files = validLayout();
  files["ko/c.json"] = renderDomainFile({ "c.one": "씨 {n}", "zz.only": "고아" });
  withCatalogs(files, (dir) => {
    assert.throws(() => fixCatalogLayout(dir, LOCALES), /ko zz\.only has no English domain file/);
    assert.equal(NodeFS.existsSync(NodePath.join(dir, "ko/zz.json")), false);
  });
});
