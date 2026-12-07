import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { DESKTOP_TEXT_EN } from "../../apps/desktop/src/i18n/desktopText.ts";
import { findDesktopHardcoded, scanDesktopHardcoded } from "./desktop-i18n-hardcoded.ts";

const root = process.cwd();
test("detects native text in properties, templates, branches and button arrays", () => {
  const text = 'const dialog = { title: "Title", message: `Hello ${name}`, detail: busy ? "Busy" : desktopText("ok"), buttons: ["Cancel", desktopText("ok")], checkboxLabel: "Remember" };';
  assert.deepEqual(findDesktopHardcoded("apps/desktop/src/example.ts", text).map((x) => [x.property, x.text]), [["title", "Title"], ["message", "Hello {}"], ["detail", "Busy"], ["buttons", "Cancel"], ["checkboxLabel", "Remember"]]);
  assert.equal(findDesktopHardcoded("apps/desktop/src/shell/externalLauncher.ts", 'const x = { label: "Cursor" };').length, 0);
  assert.equal(findDesktopHardcoded("apps/desktop/src/other.ts", 'const x = { label: "Cursor" };').length, 1);
  assert.deepEqual(findDesktopHardcoded("apps/desktop/src/updates/example.ts", 'throw new Error("Update failed.");').map((x) => x.text), ["Update failed."]);
  assert.equal(findDesktopHardcoded("apps/desktop/src/updates/example.ts", 'throw new Error(externalError.message);').length, 0);
  assert.deepEqual(findDesktopHardcoded("apps/desktop/src/other.ts", 'const x = { detail: ["Warning", value].join("\\n") };').map((x) => x.text), ["Warning"]);
});
test("desktop user-facing properties come from the catalog", () => {
  const found = scanDesktopHardcoded(root);
  assert.deepEqual(found, [], found.map((x) => `${x.file}:${x.line} ${x.property} ${x.text}`).join("\n"));
});
test("desktop IDs match English in the web catalog", () => {
  const en = JSON.parse(fs.readFileSync(path.join(root, "apps/web/src/i18n/translations/en.json"), "utf8")) as Record<string, string>;
  // The renderer fills the machine word for the platform before it sends these (apps/web/src/i18n/machine.ts); main's
  // English fallback is the macOS wording.
  const onMac = (value: string | undefined) => value?.replaceAll("{machineNoun}", "Mac");
  for (const [id, text] of Object.entries(DESKTOP_TEXT_EN)) assert.equal(onMac(en[`desktop.${id}`]), text, id);
});
