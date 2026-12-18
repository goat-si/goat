import test from "node:test";
import assert from "node:assert/strict";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import { HOT_MAP_CONTEXT_READERS, hotMapContextReaderStaleFindings, liftedPerfSafetyFindings, mobileLazyImportStaleFindings, perfSafetyFindings, type MobileLazyImportEntry } from "./ratchet-perf-safety.ts";
import { deepRelativePackageFindings, importReaderMisses, isReexportShim, liftedPackageStaleFindings, structuralCountFindings } from "./ratchet-lattice.ts";
import { analyzeSource, type RatchetId } from "./ratchets.ts";
import { isBudgetedFile } from "./ratchet-source.ts";

const repoRoot = NodePath.join(NodePath.dirname(fileURLToPath(import.meta.url)), "../..");
const readRepoText = (file: string) => (NodeFS.existsSync(NodePath.join(repoRoot, file)) ? NodeFS.readFileSync(NodePath.join(repoRoot, file), "utf8") : undefined);

const lines = (ratchet: RatchetId, file: string, source: string) =>
  perfSafetyFindings(file, source).filter((f) => f.ratchet === ratchet).map((f) => f.line);

test("hot-map-subscriptions: whole-store, identity, new-collection and hot-map selectors without useShallow", () => {
  const source = [
    "export function A({ threadId }: { threadId: string }) {",
    "  const all = useUiStateStore();",
    "  const same = useUiStateStore((s) => s);",
    "  const byKey = useRightPanelStore((state) => state.byThreadKey);",
    "  const visited = useUiStateStore((s) => s.threadLastVisitedAtById);",
    "  const entries = usePromptStashStore((state) => state.entries);",
    "  const picked = useUiStateStore((s) => ({ a: s.a, b: s.b }));",
    "  const values = useAgentCursorStore((s) => Object.values(s.items));",
    "  const open = useUiStateStore((s) => s.list.filter(Boolean));",
    "  const tabs = useBrowserSurfaceStore(function (s) { return s.activityByTabId; });",
    "  const shallow = useUiStateStore(useShallow((s) => ({ a: s.a })));",
    "  const setter = useChangesFilterStore((state) => state.setQuery);",
    "  const one = useRightPanelStore((state) => state.byThreadKey[threadId]);",
    "  const deep = useRightPanelStore((state) => state.byThreadKey.get(threadId));",
    "  const external = useSyncExternalStore(subscribe, getSnapshot);",
    "  const named = useUiStateStore(selectProjectOrder);",
    "  const isOpenByDefault = useUiStateStore((s) => s.isOpenByDefault);",
    "  const renamed = useUiStateStore(shallowly((s) => [s.a, s.b]));",
    "  const fresh = useUiStateStore((s) => new Map(s.pairs));",
    "  const either = useUiStateStore((s) => (threadId ? s.itemsById : s.fallback));",
    "  const tabIndex = useUiStateStore((s) => s.tabIndex);",
    "  return [all, same, byKey, visited, entries, picked, values, open, tabs, shallow, setter, one, deep, external, named, isOpenByDefault, renamed, fresh, either, tabIndex];",
    "}",
  ].join("\n");
  const withImport = 'import { useShallow, useShallow as shallowly } from "zustand/react/shallow";\n' + source;
  assert.deepEqual(lines("hot-map-subscriptions", "apps/web/src/a/A.tsx", withImport), [3, 4, 5, 6, 7, 8, 9, 10, 11, 20, 21]);
  // Without the zustand import, useShallow and shallowly are plain wrappers: their selectors are read through.
  assert.deepEqual(lines("hot-map-subscriptions", "apps/mobile/src/a/A.tsx", source), [2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 18, 19, 20]);
  assert.deepEqual(lines("hot-map-subscriptions", "apps/web/src/a/A.test.tsx", withImport), []);
  assert.deepEqual(lines("hot-map-subscriptions", "scripts/a.ts", source), []);
  const declaration = "export function useSnoozeSettingsStore(): SnoozeStore {\n  return useSyncExternalStore(subscribe, get);\n}\n";
  assert.deepEqual(lines("hot-map-subscriptions", "apps/web/src/a/store.ts", declaration), []);
});

test("hot-map-subscriptions: a reviewed context reader is exempt only for its hook, its count and while it reads context", () => {
  const react = 'import { createContext, use, useContext } from "react";\nconst Context = createContext<Store | null>(null);';
  const guarded = [
    react,
    "function useRouteStore(): Store {",
    "  const value = use(Context);",
    "  if (!value) {",
    '    throw new Error("outside the provider");',
    "  }",
    "  return value;",
    "}",
    "export function useA() { const store = useRouteStore(); return store.present; }",
    "export function useB() { const store = useRouteStore(); return store.clear; }",
  ];
  const file = "apps/mobile/src/a/route.tsx";
  const entry = (count: number, hook = "useRouteStore") => ({ [file]: [{ hook, count, reason: "stable store object from context" }] });
  const at = (source: string[], readers: Parameters<typeof perfSafetyFindings>[3]) =>
    perfSafetyFindings(file, source.join("\n"), [], readers).filter((f) => f.ratchet === "hot-map-subscriptions").map((f) => f.line);
  assert.deepEqual(at(guarded, {}), [10, 11]);
  assert.deepEqual(at(guarded, entry(2)), []);
  // The count is exact: a third call is a finding, and the entry never covers another hook or another file.
  assert.deepEqual(at([...guarded, "export function useC() { return useRouteStore(); }"], entry(2)), [12]);
  assert.deepEqual(at(guarded, entry(2, "useOtherStore")), [10, 11]);
  assert.deepEqual(perfSafetyFindings("apps/mobile/src/a/other.tsx", guarded.join("\n"), [], entry(2)).filter((f) => f.ratchet === "hot-map-subscriptions").map((f) => f.line), [10, 11]);
  // A direct return of useContext(...) is a context read too.
  const direct = [react, "function useRouteStore() {", "  return useContext(Context);", "}", "export function useA() { return useRouteStore().present; }"];
  assert.deepEqual(at(direct, entry(1)), []);
  // Only React's own use/useContext of a context this file creates: a same-named helper, or use() of anything else, is not.
  const lookalike = ['import { use } from "./myHooks";', "function useRouteStore() {", "  return use(Context);", "}", "export function useA() { return useRouteStore().present; }"];
  assert.deepEqual(at(lookalike, entry(1)), [5]);
  const notAContext = ['import { use } from "react";', "const store = createStore();", "function useRouteStore() {", "  return use(store);", "}", "export function useA() { return useRouteStore().present; }"];
  assert.deepEqual(at(notAContext, entry(1)), [6]);
  // Anything else in the declaration makes its calls findings again.
  const subscribes = [react, "function useRouteStore() {", "  const value = use(Context);", "  useSyncExternalStore(value.subscribe, value.get);", "  return value;", "}", "export function useA() { return useRouteStore().present; }"];
  assert.deepEqual(at(subscribes, entry(1)), [8]);
  const transformed = [react, "function useRouteStore() {", "  const value = use(Context);", "  if (!value) throw new Error(\"x\");", "  return { ...value };", "}", "export function useA() { return useRouteStore().present; }"];
  assert.deepEqual(at(transformed, entry(1)), [8]);
  const elseBranch = [react, "function useRouteStore() {", "  const value = use(Context);", "  if (!value) { throw new Error(\"x\"); } else { log(); }", "  return value;", "}", "export function useA() { return useRouteStore().present; }"];
  assert.deepEqual(at(elseBranch, entry(1)), [8]);
  const notContext = [react, "function useRouteStore() {", "  return useStore(api);", "}", "export function useA() { return useRouteStore().present; }"];
  assert.deepEqual(at(notContext, entry(1)), [6]);
});

test("hot-map-subscriptions: a context reader entry whose file, context read or calls are gone is stale", () => {
  const file = "apps/mobile/src/a/route.tsx";
  const reader = ['import { createContext, use } from "react";', "const Context = createContext(null);", "function useRouteStore() {", "  return use(Context);", "}", "export function useA() { return useRouteStore().present; }"].join("\n");
  const stale = (readers: Parameters<typeof hotMapContextReaderStaleFindings>[0], text: string | undefined) =>
    hotMapContextReaderStaleFindings(readers, () => text).map((f) => f.detail);
  const one = (count: number) => ({ [file]: [{ hook: "useRouteStore", count, reason: "r" }] });
  assert.deepEqual(stale(one(1), reader), []);
  assert.equal(stale(one(2), reader).length, 1);
  assert.match(stale(one(2), reader)[0] ?? "", /allows 2 calls of useRouteStore, the file has 1/u);
  assert.match(stale(one(1), undefined)[0] ?? "", /the file is gone/u);
  assert.match(stale(one(1), reader.replace("return use(Context);", "return useStore(api);"))[0] ?? "", /no longer reads context/u);
  // The repo's own list is exact.
  assert.deepEqual(hotMapContextReaderStaleFindings(HOT_MAP_CONTEXT_READERS, (path) => readRepoText(path)), []);
});

test("loop-string-concat: += of a string binding or a string literal inside a loop or forEach callback", () => {
  const source = [
    "export function render(xs: string[], el: { textContent: string }, init: () => string, p: string) {",
    '  let out = "";',
    "  for (const x of xs) {",
    "    out += x;",
    "  }",
    "  let n = 0;",
    "  for (let i = 0; i < xs.length; i++) n += xs.length;",
    '  while (n-- > 0) el.textContent += "a";',
    "  let s: string = init();",
    "  do { s += p; } while (s.length < 3);",
    "  xs.forEach((x) => {",
    "    out += x;",
    "  });",
    '  out += "tail";',
    '  let shadow = "";',
    "  for (const x of xs) {",
    "    let shadow = 0;",
    "    shadow += x.length;",
    '    const later = () => { out += "never per iteration"; };',
    "    later();",
    "  }",
    "  for (const x in el) p += \u0060$" + "{x}\\n\u0060;",
    "  for (const x of xs) out = out + x;",
    "  for (const x of xs) n = n + x.length;",
    '  xs.map((x) => { out += x; return x; });',
    "  return [out, s, shadow, p];",
    "}",
  ].join("\n");
  assert.deepEqual(lines("loop-string-concat", "packages/client/src/render.ts", source), [4, 8, 10, 12, 22, 23, 25]);
  assert.deepEqual(lines("loop-string-concat", "packages/client/src/render.test.ts", source), []);
});

test("ime-enter-guard-missing: Enter checks in DOM code need an IME composition guard in their function chain", () => {
  const source = [
    "export function Box({ submit }: { submit: () => void }) {",
    '  const onA = (e: KeyboardEvent) => { if (e.key === "Enter") submit(); };',
    '  const onB = (e: KeyboardEvent) => { if (isImeComposingEvent(e)) return; if (e.key === "Enter") submit(); };',
    '  const onC = (e: KeyboardEvent) => { if (e.key === "Enter" && !e.isComposing) submit(); };',
    '  const onD = (e: KeyboardEvent) => { if (e.keyCode === 229) return; if ("Enter" === e.key) submit(); };',
    "  const onE = (e: KeyboardEvent) => {",
    "    switch (e.key) {",
    '      case "Enter":',
    "        submit();",
    "    }",
    "  };",
    '  const onF = (e: KeyboardEvent) => { if ("Enter" !== e.key) return; submit(); };',
    "  const onG = (e: KeyboardEvent) => {",
    "    if (e.nativeEvent.isComposing) return;",
    '    [1].forEach(() => { if (e.key === "Enter") submit(); });',
    "  };",
    '  const onH = (e: KeyboardEvent) => { if (e.key === "Escape") submit(); };',
    '  const onI = (e: KeyboardEvent) => { if (e.code === "NumpadEnter") submit(); };',
    "  const onJ = (e: KeyboardEvent) => { if (e.keyCode === 13) submit(); };",
    '  const onK = ({ key }: KeyboardEvent) => { if (key === "Enter") submit(); };',
    '  const onL = (e: { nativeEvent: KeyboardEvent }) => { if (e.nativeEvent.key === "Enter") submit(); };',
    "  const onM = (e: KeyboardEvent) => { isImeComposingEvent; if (e.key === \"Enter\") submit(); };",
    "  const onN = (e: KeyboardEvent) => { const isComposing = false; if (!isComposing && e.key === \"Enter\") submit(); };",
    "  const onO = ({ key, isComposing }: KeyboardEvent) => { if (key === \"Enter\" && !isComposing) submit(); };",
    "  const onP = (e: { isComposing: boolean; key: string }) => { if (isComposingLike(e)) return; if (e.key === \"Enter\") submit(); };",
    "  const onQ = (e: KeyboardEvent) => { if (imeBusy(e)) return; if (e.key === \"Enter\") submit(); };",
    "  return [onA, onB, onC, onD, onE, onF, onG, onH, onI, onJ, onK, onL, onM, onN, onO, onP, onQ];",
    "}",
  ].join("\n");
  // Without the import from the IME helper module, isImeComposingEvent (line 3) is an unknown local name, not a guard.
  assert.deepEqual(lines("ime-enter-guard-missing", "apps/web/src/Box.tsx", source), [2, 3, 8, 12, 18, 19, 20, 21, 22, 23, 25, 26]);
  assert.deepEqual(lines("ime-enter-guard-missing", "packages/bot-face/src/Box.tsx", source).length, 12);
  const aliased = 'import { isImeComposingEvent, isImeComposingEvent as imeBusy } from "~/ui-state/ime";\n' + source;
  assert.deepEqual(lines("ime-enter-guard-missing", "apps/web/src/Box.tsx", aliased), [3, 9, 13, 19, 20, 21, 22, 23, 24, 26], "an imported alias is the guard");
  const lookalike = 'import { isImeComposingEvent } from "./myIme";\n' + source;
  assert.deepEqual(lines("ime-enter-guard-missing", "apps/web/src/Box.tsx", lookalike).length, 12, "a helper of the same name from another module is not the guard");
  const sibling = 'import { isImeComposingEvent } from "./ime.ts";\n' + source;
  assert.deepEqual(lines("ime-enter-guard-missing", "apps/web/src/ui-state/Box.tsx", sibling), [3, 9, 13, 19, 20, 21, 22, 23, 24, 26, 27], "a ui-state module imports the guard as ./ime (imeBusy is no alias here)");
  assert.deepEqual(lines("ime-enter-guard-missing", "apps/web/src/Box.tsx", sibling).length, 12, "./ime outside ui-state is another module");
  assert.deepEqual(lines("ime-enter-guard-missing", "apps/mobile/src/Box.tsx", source), []);
  assert.deepEqual(lines("ime-enter-guard-missing", "apps/web/src/Box.test.tsx", source), []);
});

// #5660: a form submits on Enter by itself, so the IME Enter that ends a composition submitted it; the explicit-Enter
// ratchet above cannot see that. A <form onSubmit> needs the IME form props (ui-state/imeForm.ts), not overridden after
// the spread; an onKeyDown that checks isImeComposingEvent misses Chrome's second, plain Enter.
test("form-ime-submit-guard-missing: <form onSubmit> without the IME form props, or with them overridden", () => {
  const source = [
    'import { useImeSafeFormProps as useIme, createImeSafeFormProps } from "../ui-state/imeForm.ts";',
    'import { isImeComposingEvent } from "../ui-state/ime.ts";',
    "export function Box({ submit, keys }: { submit: () => void; keys: () => void }) {",
    "  const imeForm = useIme();",
    "  const other = { onKeyDown: keys };",
    "  return [",
    "    <form onSubmit={submit}><input /></form>,",
    "    <form {...imeForm} onSubmit={submit}><input /></form>,",
    "    <form {...createImeSafeFormProps()} onSubmit={submit}><input /></form>,",
    "    <form onKeyDown={(e) => { if (isImeComposingEvent(e)) e.preventDefault(); }} onSubmit={submit}><input /></form>,",
    "    <form onKeyDown={keys} onSubmit={submit}><input /></form>,",
    "    <form {...other} onSubmit={submit}><input /></form>,",
    "    <form><input /></form>,",
    "    <div onSubmit={submit} />,",
    "    <form {...imeForm} onKeyDown={keys} onSubmit={submit}><input /></form>,",
    "    <form onKeyDown={keys} {...imeForm} onSubmit={submit}><input /></form>,",
    "    <form {...imeForm} onBlurCapture={keys} onSubmit={submit}><input /></form>,",
    "  ];",
    "}",
  ].join("\n");
  assert.deepEqual(lines("form-ime-submit-guard-missing", "apps/web/src/Box.tsx", source), [7, 10, 11, 12, 15, 17]);
  const lookalike = source.replace('"../ui-state/imeForm.ts"', '"./myImeForm"');
  assert.deepEqual(lines("form-ime-submit-guard-missing", "apps/web/src/Box.tsx", lookalike), [7, 8, 9, 10, 11, 12, 15, 16, 17], "the props must come from the IME form module");
  assert.deepEqual(lines("form-ime-submit-guard-missing", "apps/mobile/src/Box.tsx", source), []);
  assert.deepEqual(lines("form-ime-submit-guard-missing", "apps/web/src/Box.test.tsx", source), []);
});

test("mobile-unsafe-dynamic-imports: import() of react-native, expo and the app's own native packages", () => {
  const source = [
    "export async function load() {",
    '  const fs = await import("expo-file-system");',
    '  const rn = await import("react-native");',
    '  const web = await import("react-native-webview");',
    '  const net = await import("@react-native-community/netinfo");',
    '  const core = await import("@react-native/assets-registry");',
    '  const own = await import("@goat/mobile/native");',
    '  const expo = await import("expo");',
    '  const local = await import("./local");',
    '  const other = await import("exponential-backoff");',
    "  const dynamic = await import(\u0060expo-$" + "{name}\u0060);",
    "  return [fs, rn, web, net, core, own, expo, local, other, dynamic];",
    "}",
    'export type Fs = typeof import("expo-file-system");',
    'import { File } from "expo-file-system";',
    "export const keep = File;",
  ].join("\n");
  assert.deepEqual(lines("mobile-unsafe-dynamic-imports", "apps/mobile/src/lib/load.ts", source), [2, 3, 4, 5, 6, 7, 8, 11]);
  assert.deepEqual(lines("mobile-unsafe-dynamic-imports", "apps/mobile/modules/goat-pen-rs/src/load.ts", source).length, 8);
  assert.deepEqual(lines("mobile-unsafe-dynamic-imports", "packages/client-runtime/src/load.ts", source).length, 8);
  assert.deepEqual(lines("mobile-unsafe-dynamic-imports", "apps/web/src/load.ts", source), []);
  assert.deepEqual(lines("mobile-unsafe-dynamic-imports", "apps/mobile/index.ts", source).length, 8, "the app's root entry is scanned");
  assert.deepEqual(lines("mobile-unsafe-dynamic-imports", "apps/mobile/src/lib/load.test.ts", source), []);

  const allowlist: readonly MobileLazyImportEntry[] = [{ file: "apps/mobile/src/lib/load.ts", specifier: "expo-file-system", count: 1, reason: "fixture" }];
  const allowed = perfSafetyFindings("apps/mobile/src/lib/load.ts", source, allowlist).filter((f) => f.ratchet === "mobile-unsafe-dynamic-imports");
  assert.deepEqual(allowed.map((f) => f.line), [3, 4, 5, 6, 7, 8, 11]);
  const twice = 'export const a = () => import("expo-file-system");\nexport const b = () => import("expo-file-system");\n';
  assert.deepEqual(
    perfSafetyFindings("apps/mobile/src/lib/load.ts", twice, allowlist).filter((f) => f.ratchet === "mobile-unsafe-dynamic-imports").map((f) => f.line),
    [2],
    "an entry covers only its count",
  );
  const read = (file: string) => (file === "apps/mobile/src/lib/load.ts" ? "export const x = 1;\n" : undefined);
  assert.deepEqual(
    mobileLazyImportStaleFindings([...allowlist, { file: "apps/mobile/src/gone.ts", specifier: "expo", count: 1, reason: "fixture" }], read).map((f) => [f.file, f.ratchet]),
    [["apps/mobile/src/lib/load.ts", "mobile-unsafe-dynamic-imports"], ["apps/mobile/src/gone.ts", "mobile-unsafe-dynamic-imports"]],
  );
});

test("mobile-unsafe-dynamic-imports: native bridges load only through lazyNativeModules.ts and hold one export *", () => {
  const caller = [
    'export const fs = () => import("../native/lazy/fileSystem");',
    "export const pen = () => import(\u0060../native/lazy/$" + "{name}\u0060);",
    'export const ok = () => import("../native/lazyNativeModules");',
    'export const other = () => import("./reactNativeRuntime");',
    'export type Fs = typeof import("../native/lazy/fileSystem");',
    'import { File } from "../native/lazy/fileSystem";',
    'import type { File as F } from "../native/lazy/fileSystem";',
    'export * from "../native/lazy/crypto";',
    'export type { Paths } from "../native/lazy/fileSystem";',
    'const req = require("../native/lazy/haptics");',
    "export const above = () => import(\u0060../native/$" + "{dir}/fileSystem\u0060);",
    'export const joined = () => import("../native/" + "lazy/fileSystem");',
    "export const sibling = () => import(\u0060./$" + "{name}\u0060);",
  ].join("\n");
  assert.deepEqual(lines("mobile-unsafe-dynamic-imports", "apps/mobile/src/lib/load.ts", caller), [1, 2, 6, 8, 10, 11, 12]);
  const staticOnly = 'import { File } from "../native/lazy/fileSystem";\nexport const f = File;\n';
  assert.deepEqual(lines("mobile-unsafe-dynamic-imports", "apps/mobile/src/lib/load.ts", staticOnly), [1], "a file with no import() is still read");
  const loader = 'export const loadFileSystem = () => import("./lazy/fileSystem");\n';
  assert.deepEqual(lines("mobile-unsafe-dynamic-imports", "apps/mobile/src/native/lazyNativeModules.ts", loader), []);
  assert.deepEqual(lines("mobile-unsafe-dynamic-imports", "apps/mobile/src/native/other.ts", loader), [1], "only the loader may reach the bridges");
  const bridge = '// Loaded only through loadFileSystem.\nexport * from "expo-file-system";\n';
  assert.deepEqual(lines("mobile-unsafe-dynamic-imports", "apps/mobile/src/native/lazy/fileSystem.ts", bridge), []);
  assert.deepEqual(lines("mobile-unsafe-dynamic-imports", "apps/mobile/src/native/lazy/highlights.ts", 'export * from "@goat/mobile-highlights-native";\n'), []);
  for (const commonJs of ["react-native", "@react-native/assets-registry", "react-native-webview"]) {
    assert.deepEqual(
      lines("mobile-unsafe-dynamic-imports", "apps/mobile/src/native/lazy/rn.ts", `export * from "${commonJs}";\n`),
      [1],
      `${commonJs}: export * reads every export, getters included`,
    );
  }
  const stray = [
    'export * from "expo-file-system";',
    'export * from "expo-crypto";',
    'export { File } from "expo-file-system";',
    'export * as FS from "expo-file-system";',
    'import "expo-crypto";',
    "export const extra = 1;",
  ].join("\n");
  assert.deepEqual(lines("mobile-unsafe-dynamic-imports", "apps/mobile/src/native/lazy/fileSystem.ts", stray), [2, 3, 4, 5, 6]);
});

test("react-effect-hooks-justified counts the effect hooks a reason comment takes out of react-effect-hooks", () => {
  const source = [
    "export function A() {",
    "  // ratchet-allow react-effect-hooks -- subscribes to the window size",
    "  useEffect(() => {}, []);",
    "  useLayoutEffect(() => {}, []);",
    "  // oxlint-disable-next-line goat/react-effect-budget -- measures layout",
    "  React.useEffect(() => {}, []);",
    "}",
  ].join("\n");
  const byRatchet = (file: string) => analyzeSource(file, source).filter((f) => f.ratchet.startsWith("react-effect-hooks")).map((f) => [f.ratchet, f.line]);
  assert.deepEqual(byRatchet("apps/web/src/A.tsx"), [["react-effect-hooks-justified", 3], ["react-effect-hooks", 4], ["react-effect-hooks-justified", 6]]);
  assert.deepEqual(byRatchet("apps/web/src/A.test.tsx"), []);
});

test("structural countdowns: runtime-overrides, components and non-shim client-runtime production files", () => {
  const files = [
    "apps/web/src/runtime-overrides/a.ts",
    "apps/web/src/runtime-overrides/b.tsx",
    "apps/web/src/runtime-overrides/b.test.tsx",
    "apps/web/src/runtime-overrides/types.d.ts",
    "apps/web/src/runtime-overrides/style.css",
    "apps/web/src/components/ChatView.tsx",
    "apps/web/src/components/ui/button.tsx",
    "apps/web/src/components/__tests__/x.ts",
    "packages/client-runtime/src/clock.ts",
    "packages/client-runtime/src/real.ts",
    "packages/client-runtime/src/barrel.ts",
    "packages/client-runtime/src/real.test.ts",
    "packages/client-runtime/package.json",
  ];
  const texts: Record<string, string> = {
    "packages/client-runtime/src/clock.ts": 'export * from "@goat2/client/clock";\n',
    "packages/client-runtime/src/real.ts": 'import { a } from "@goat2/client";\nexport const b = a + 1;\n',
    "packages/client-runtime/src/barrel.ts": 'export * from "./real.ts";\n',
  };
  const found = structuralCountFindings(files, (file) => texts[file] ?? "export const x = 1;\n");
  const byRatchet = (id: RatchetId) => found.filter((f) => f.ratchet === id).map((f) => f.file);
  assert.deepEqual(byRatchet("web-runtime-overrides"), ["apps/web/src/runtime-overrides/a.ts", "apps/web/src/runtime-overrides/b.tsx"]);
  assert.deepEqual(byRatchet("web-components-dir-files"), ["apps/web/src/components/ChatView.tsx", "apps/web/src/components/ui/button.tsx"]);
  assert.deepEqual(byRatchet("client-runtime-nonshim-prod-files"), ["packages/client-runtime/src/real.ts", "packages/client-runtime/src/barrel.ts"]);
  assert.equal(isReexportShim('/** Moved to @goat2/client. */\nexport { a, type B } from "@goat2/client/a";\nexport * from "@goat2/client/b";\n'), true);
  assert.equal(isReexportShim('import { a } from "@goat2/client/a";\nexport { a };\n'), false);
  assert.equal(isReexportShim('export type { A } from "@goat2/contracts-rs";\n'), true);
  assert.equal(isReexportShim('export * from "@goat2/client-runtime/state";\n'), false, "its own package is not another package");
  assert.equal(isReexportShim('export * from "./local";\n'), false);
  assert.equal(isReexportShim('export * from "@goat2/client/a";\nexport const b = 1;\n'), false);
  assert.equal(isReexportShim(""), false);
});

test("deep-relative-package: relative imports that reach into another package's or app's folder", () => {
  const source = [
    'import { a } from "../../../packages/shared/src/a";',
    'export * from "../../../packages/contracts/src/b.ts";',
    'import { c } from "./c";',
    'import { d } from "@goat2/shared";',
    'const e = () => import("../../../packages/client-runtime/src/e");',
    'type F = typeof import("../../../packages/contracts-rs/src/f");',
    'import { g } from "../../mobile/src/g";',
    'import { h } from "../src/h";',
  ].join("\n");
  const found = (file: string, text = source) => deepRelativePackageFindings(file, text).map((f) => [f.line, f.detail]);
  assert.deepEqual(found("apps/web/src/x.ts"), [
    [1, "packages/shared"], [2, "packages/contracts"], [5, "packages/client-runtime"], [6, "packages/contracts-rs"], [7, "apps/mobile"],
  ]);
  assert.deepEqual(found("packages/shared/src/x/y.ts", 'import { a } from "../../../shared/src/a";\nimport { b } from "../../../client/src/b";\n'), [[2, "packages/client"]]);
  assert.deepEqual(found("apps/web/src/x.test.ts"), []);
  assert.deepEqual(found("scripts/x.ts"), []);
});

test("lifted v1 packages: only the frozen file list leaves the code budget; a new or split file is budgeted", () => {
  assert.equal(isBudgetedFile("packages/client-runtime/src/state/archivedThreads.ts"), false);
  assert.equal(isBudgetedFile("packages/shared/src/git.ts"), false);
  assert.equal(isBudgetedFile("packages/client-runtime/src/state/archivedThreadsPart2.ts"), true);
  assert.equal(isBudgetedFile("packages/contracts/src/brandNew.ts"), true);
  assert.equal(isBudgetedFile("packages/pen-protocol/src/brandNew.ts"), true);
  const stale = liftedPackageStaleFindings(new Set(["packages/shared/src/git.ts", "packages/shared/src/gone.ts"]), (file) => file !== "packages/shared/src/gone.ts");
  assert.deepEqual(stale.map((f) => [f.ratchet, f.file]), [["lifted-v1-package-stale-files", "packages/shared/src/gone.ts"]]);
});


test("the perf and safety scanners also read the lifted v1 package files the code budget leaves out", () => {
  const loop = 'export function f(xs: string[]) {\n  let out = "";\n  for (const x of xs) out += x;\n  return out;\n}\n';
  const files: Record<string, string> = { "packages/client-runtime/src/state/a.ts": loop, "packages/shared/src/b.ts": loop };
  const found = liftedPerfSafetyFindings(
    ["packages/client-runtime/src/state/a.ts", "packages/shared/src/b.ts", "packages/shared/src/gone.ts"],
    new Set(["packages/shared/src/b.ts"]),
    (file) => files[file],
  );
  assert.deepEqual(found.map((f) => [f.ratchet, f.file, f.line]), [["loop-string-concat", "packages/client-runtime/src/state/a.ts", 3]]);
});

test("the TypeScript backstop reports a workspace import the Python reader missed, and nothing when they agree", () => {
  const text = 'import { a } from "./a";\nexport * as B from "./b";\nimport React from "react";\n';
  const read = () => text;
  assert.deepEqual(importReaderMisses({ "apps/web/src/x.ts": ["./a", "./b", "react"] }, read), []);
  assert.deepEqual(importReaderMisses({ "apps/web/src/x.ts": ["./b"] }, read).map((f) => [f.file, f.detail]), [
    ["apps/web/src/x.ts", "scripts/check-frontend-layers.py read_imports missed ./a, which TypeScript reads"],
  ]);
});
