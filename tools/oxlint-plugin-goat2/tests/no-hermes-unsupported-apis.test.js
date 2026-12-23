// @ts-check
import rule from "../src/rules/no-hermes-unsupported-apis.js";
import { code, ruleTester } from "./helpers.js";

const phone = "packages/goat2-client/src/lib/text.ts";
const intl = (/** @type {string} */ api) => ({ messageId: "missingIntl", data: { api } });
const missing = (/** @type {string} */ api) => ({ messageId: "missingGlobal", data: { api } });
const weak = (/** @type {string} */ api) => ({ messageId: "weakReference", data: { api } });
const dynamic = (/** @type {string} */ kind, /** @type {string} */ name) => ({ messageId: "dynamicImport", data: { kind, name } });

ruleTester().run("no-hermes-unsupported-apis", rule, {
  valid: [
    { name: "outside phone code", filename: "apps/web/src/lib/text.ts", code: "const copy = structuredClone(value);" },
    { filename: phone, code: "const segmenter = typeof Intl.Segmenter === \"function\" ? new Intl.Segmenter(\"en\") : null;" },
    { filename: phone, code: "if (typeof structuredClone === \"function\") { copy = structuredClone(value); }" },
    { filename: phone, code: "const copy = typeof structuredClone === \"function\" && structuredClone(value);" },
    {
      name: "an early return on the feature test",
      filename: phone,
      code: code("export function copy(value) {", "  if (typeof structuredClone !== \"function\") return clone(value);", "  return structuredClone(value);", "}"),
    },
    { filename: phone, code: "if (\"Segmenter\" in Intl) { words = new Intl.Segmenter(\"en\"); }" },
    { filename: phone, code: "const copy = globalThis.structuredClone ? globalThis.structuredClone(value) : clone(value);" },
    { filename: phone, code: "const copy = typeof structuredClone === \"undefined\" ? clone(value) : structuredClone(value);" },
    { filename: phone, code: "const copied = typeof structuredClone !== \"function\" || structuredClone(value);" },
    { filename: phone, code: code("const { Segmenter: Words = FallbackSegmenter } = Intl;", "const words = new Words(\"en\");") },
    { filename: "packages/client-runtime/src/features/share/loaders.tsx", code: "export async function LoadSharing() { return import(\"expo-sharing\"); }" },
    {
      name: "an early exit on either of two absence tests",
      filename: phone,
      code: code(
        "export function words(text) {",
        "  if (typeof Intl === \"undefined\" || typeof Intl.Segmenter !== \"function\") return null;",
        "  return new Intl.Segmenter(\"en\");",
        "}",
      ),
    },
    {
      name: "an early exit on an absence test or an unrelated one",
      filename: phone,
      code: code("export function split(text) {", "  if (!Intl.Segmenter || text.length === 0) return [text];", "  return [...new Intl.Segmenter(\"en\").segment(text)];", "}"),
    },
    {
      name: "one early exit guarding two APIs",
      filename: phone,
      code: code("export function setup() {", "  if (!Intl.Segmenter || !Intl.PluralRules) return;", "  words = new Intl.Segmenter();", "  rules = new Intl.PluralRules();", "}"),
    },
    { filename: phone, code: "const copy = typeof structuredClone !== \"function\" || value == null ? clone(value) : structuredClone(value);" },
    { filename: phone, code: "const list = !Intl.ListFormat || compact ? null : new Intl.ListFormat(\"en\");" },
    {
      name: "a read stored in a local and constructed only when present",
      filename: phone,
      code: code(
        "const segmenter = (() => {",
        "  const Constructor = (Intl as { Segmenter?: new () => object }).Segmenter;",
        "  return Constructor ? new Constructor() : null;",
        "})();",
      ),
    },
    { filename: phone, code: code("// hermes-safe: installed by the i18n polyfills before any caller runs", "const rules = new Intl.PluralRules(\"en\");") },
    { filename: phone, code: "type Clone = typeof structuredClone;" },
    { filename: phone, code: code("function structuredClone(value) { return clone(value); }", "const copy = structuredClone(input);") },
    { filename: phone, code: "const format = new Intl.NumberFormat(\"en\");" },
    { name: "passing the member along does not throw", filename: phone, code: "installSegmenter(Intl.Segmenter);" },
    { filename: "packages/goat2-client/src/lib/text.web.ts", code: "const copy = structuredClone(value);" },
    { filename: "packages/goat2-client/src/lib/text.test.ts", code: "const copy = structuredClone(value);" },
    { filename: "packages/client-runtime/src/features/heavy/HeavyScreen.tsx", code: "const Heavy = lazy(() => import(\"./Heavy\"));" },
    { filename: phone, code: "export async function loadSharing() { return import(\"expo-sharing\"); }" },
  ],
  invalid: [
    { filename: phone, code: "const words = new Intl.Segmenter(\"en\", { granularity: \"word\" });", errors: [intl("Intl.Segmenter")] },
    { filename: phone, code: "const locales = Intl.PluralRules.supportedLocalesOf([\"en\"]);", errors: [intl("Intl.PluralRules")] },
    { filename: "packages/client-runtime/src/state/copy.ts", code: "const copy = structuredClone(value);", errors: [missing("structuredClone")] },
    { filename: phone, code: "const copy = globalThis.structuredClone(value);", errors: [missing("structuredClone")] },
    { filename: phone, code: "const pattern = new URLPattern({ pathname: \"/t/:id\" });", errors: [missing("URLPattern")] },
    { filename: phone, code: code("const { PluralRules } = Intl;", "const rules = new PluralRules(\"en\");"), errors: [intl("Intl.PluralRules")] },
    { filename: phone, code: code("const Constructor = Intl.Segmenter;", "const words = new Constructor(\"en\");"), errors: [intl("Intl.Segmenter")] },
    { filename: phone, code: "const ref = new WeakRef(target);", errors: [weak("WeakRef")] },
    { filename: phone, code: "const registry = new FinalizationRegistry((key) => cache.delete(key));", errors: [weak("FinalizationRegistry")] },
    {
      name: "a guard for another API does not count",
      filename: phone,
      code: "if (typeof Intl.Segmenter === \"function\") copy = structuredClone(value);",
      errors: [missing("structuredClone")],
    },
    {
      name: "an early return taken when the API exists does not guard what follows",
      filename: phone,
      code: code("export function copy(value) {", "  if (typeof structuredClone === \"function\") return clone(value);", "  return structuredClone(value);", "}"),
      errors: [missing("structuredClone")],
    },
    {
      name: "the branch of a test for absence",
      filename: phone,
      code: "if (typeof structuredClone !== \"function\") { copy = structuredClone(value); }",
      errors: [missing("structuredClone")],
    },
    { filename: phone, code: "const copy = (globalThis as any).structuredClone(value);", errors: [missing("structuredClone")] },
    {
      name: "the alternate of an absence test combined with && proves nothing",
      filename: phone,
      code: "if (!Intl.Segmenter && compact) { words = null; } else { words = new Intl.Segmenter(\"en\"); }",
      errors: [intl("Intl.Segmenter")],
    },
    { filename: phone, code: code("let Words;", "Words = Intl.Segmenter;", "const words = new Words(\"en\");"), errors: [intl("Intl.Segmenter")] },
    {
      filename: "packages/client-runtime/src/features/share/ShareScreen.tsx",
      code: "export function ShareScreen() { useEffect(() => { void import(\"expo-sharing\"); }, []); return null; }",
      errors: [dynamic("component", "ShareScreen")],
    },
    {
      filename: "packages/goat2-client/src/useLoader.ts",
      code: "export function useLoader() { return import(\"./heavy\"); }",
      errors: [dynamic("hook", "useLoader")],
    },
    { name: "a Windows relative path", filename: "packages\\goat2-client\\src\\lib\\clone.ts", code: "const copy = structuredClone(value);", errors: [missing("structuredClone")] },
    {
      name: "a Windows absolute path outside the lint directory",
      filename: "C:\\work\\goat\\packages\\goat2-client\\src\\clone.ts",
      code: "const copy = structuredClone(value);",
      errors: [missing("structuredClone")],
    },
  ],
});
