import assert from "node:assert/strict";
import test from "node:test";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";

import {
  compareSecretAccess,
  formatSecretAccessDifferences,
  parseSecretAccessList,
  scanSecretAccess,
} from "../check-secret-access.ts";

function fixture(files: Record<string, string>, run: (root: string) => void): void {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-secret-access-"));
  try {
    for (const [file, contents] of Object.entries(files)) {
      const absolute = NodePath.join(root, file);
      NodeFS.mkdirSync(NodePath.dirname(absolute), { recursive: true });
      NodeFS.writeFileSync(absolute, contents);
    }
    run(root);
  } finally {
    NodeFS.rmSync(root, { recursive: true, force: true });
  }
}

function list(text: string) {
  return parseSecretAccessList(text);
}

test("an unlisted reader fails with source lines and security-review guidance", () => {
  fixture({ "crates/a/src/lib.rs": "fn read(secrets: &SecretRequests) {\n    secrets.use_secret(value);\n}\n" }, (root) => {
    const differences = compareSecretAccess(scanSecretAccess(root), list(""));
    assert.equal(differences.length, 1);
    assert.match(formatSecretAccessDifferences(differences), /symbol=use_secret path=crates\/a\/src\/lib\.rs lines=2 expected=n\/a found=1/);
    assert.match(formatSecretAccessDifferences(differences), /adding a row needs a security review/);
  });
});

test("an extra call in a listed file fails the pinned count", () => {
  fixture({ "crates/a/src/lib.rs": "fn read(secrets: &SecretRequests) {\n    secrets.use_secret(value);\n    secrets.use_secret(value);\n}\n" }, (root) => {
    const differences = compareSecretAccess(
      scanSecretAccess(root),
      list("use_secret\tcrates/a/src/lib.rs\t1\tfixture reader\n"),
    );
    assert.equal(differences.length, 1);
    assert.deepEqual(differences[0].lines, [2, 3]);
    assert.equal(differences[0].expected, 1);
    assert.equal(differences[0].found, 2);
  });
});

test("a stale row fails when its reader disappears", () => {
  fixture({ "crates/a/src/lib.rs": "fn no_secret_access() {}\n" }, (root) => {
    const differences = compareSecretAccess(
      scanSecretAccess(root),
      list("use_secret\tcrates/a/src/lib.rs\t1\tremoved reader\n"),
    );
    assert.equal(differences.length, 1);
    assert.match(differences[0].message, /stale/);
    assert.equal(differences[0].found, 0);
  });
});

test("comments, strings, test files and cfg(test) modules are ignored", () => {
  fixture({
    "crates/a/src/lib.rs": [
      "// secrets.use_secret(value);",
      "const TEXT: &str = \"secrets.use_secret(value);\";",
      "#[cfg(test)]",
      "mod tests { fn test(secrets: &SecretRequests) { secrets.use_secret(value); } }",
      "fn production() {}",
    ].join("\n"),
    "crates/a/src/tests.rs": "fn test(secrets: &SecretRequests) { secrets.use_secret(value); }\n",
  }, (root) => {
    assert.deepEqual(scanSecretAccess(root), []);
  });
});

test("consume and save_to_file use the narrow SecretRequests receiver rule", () => {
  fixture({ "crates/a/src/lib.rs": [
    "fn reads(secrets: &SecretRequests, reader: &mut Reader, cache: &Cache) {",
    "    reader.consume(1);",
    "    cache.save_to_file(path);",
    "    secrets.consume(value, scope);",
    "    secrets.save_to_file(thread, request);",
    "}",
  ].join("\n") }, (root) => {
    const findings = scanSecretAccess(root);
    assert.deepEqual(findings.map((finding) => finding.symbol), ["consume", "save_to_file"]);
    assert.deepEqual(findings.map((finding) => finding.line), [4, 5]);
  });
});

test("malformed, duplicate and unsorted rows fail list validation", () => {
  const parsed = list([
    "use_secret\tcrates/a/src/lib.rs\t1\tfirst",
    "use_secret\tcrates/a/src/lib.rs\t1\tduplicate",
    "consume\tcrates/a/src/lib.rs\t1\t",
    "read_secret_value_by_name\tcrates/a/src/z.rs\t1\tz",
    "FileSecretStore::open\tcrates/a/src/a.rs\t1\ta",
  ].join("\n"));
  assert.ok(parsed.errors.some((error) => /duplicate/.test(error.message)));
  assert.ok(parsed.errors.some((error) => /reason/.test(error.message)));
  assert.ok(parsed.errors.some((error) => /sorted/.test(error.message)));
});

test("the pinned list matches every current production reader", () => {
  const root = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "../..");
  const listPath = NodePath.join(root, "scripts/secret-access.tsv");
  const differences = compareSecretAccess(scanSecretAccess(root), parseSecretAccessList(NodeFS.readFileSync(listPath, "utf8")));
  assert.equal(formatSecretAccessDifferences(differences), "", formatSecretAccessDifferences(differences));
});
