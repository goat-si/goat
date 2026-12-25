import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import ts from "typescript";
import { trayMenuTemplate } from "./tray/trayMenu.ts";
import { quitDialogText } from "./quitPrompt.ts";
import { checkForUpdatesFromMenu } from "./updates/menuUpdateCheck.ts";
import { initialState } from "./updates/updateMachine.ts";

// A language's web catalog: the domain files in apps/web/src/i18n/translations/<locale>/ merged (as <locale>.ts does).
function webCatalog(locale: string): Record<string, string> {
  const dir = new URL(`../../web/src/i18n/translations/${locale}/`, import.meta.url);
  const files = readdirSync(dir).filter((file) => file.endsWith(".json")).sort();
  return Object.assign({}, ...files.map((file) => JSON.parse(readFileSync(new URL(file, dir), "utf8")) as Record<string, string>));
}

const korean: Record<string, string> = {
  file: "파일", trayNeedsYouOther: "확인이 필요해요 {count}", quitCountOther: "이 Mac에서 실행 중인 스레드 {count}개가 중단돼요",
  updateAvailable: "업데이트가 있어요",
};
const t = (id: string, vars?: Record<string, string | number>) =>
  (korean[id] ?? id).replace(/\{(\w+)\}/g, (_, name: string) => String(vars?.[name] ?? `{${name}}`));

test("Korean application menu is built from desktop strings", () => {
  const path = new URL("./window/DesktopApplicationMenu.ts", import.meta.url);
  const source = readFileSync(path, "utf8");
  const js = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } }).outputText;
  const exports: Record<string, unknown> = {};
  const require = createRequire(import.meta.url);
  runInNewContext(js, { exports, require: (id: string) => id === "electron" ? { Menu: {}, webContents: {} } : id.includes("desktopText") ? { desktopText: t } : require(id) });
  const build = exports.buildApplicationMenuTemplate as (actions: object, translator: typeof t) => Array<{ label?: string }>;
  const items = build({ displayName: "GOAT 2", platform: "linux", startHost() {}, restartHost() {}, zoomMain() {}, runMainContentsCommand() {} }, t);
  assert.equal(items[0]?.label, korean.file);
});

test("every entry of the application menu takes its label from the catalog, role entries too", () => {
  const source = readFileSync(new URL("./window/DesktopApplicationMenu.ts", import.meta.url), "utf8");
  const js = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } }).outputText;
  const exports: Record<string, unknown> = {};
  runInNewContext(js, { exports, require: (id: string) => id === "electron" ? { Menu: {}, webContents: {} } : { desktopText: t } });
  interface Entry { readonly label?: string; readonly role?: string; readonly type?: string; readonly submenu?: readonly Entry[] }
  const build = exports.buildApplicationMenuTemplate as (actions: object, translator: (id: string) => string) => readonly Entry[];
  const keepOnTop = { state: () => ({ checked: false, enabled: true }), toggle() {} };
  const unnamed: string[] = [];
  const visit = (entry: Entry) => {
    if (entry.type !== "separator" && !entry.label) unnamed.push(entry.role ?? "?");
    entry.submenu?.forEach(visit);
  };
  for (const locale of ["de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]) {
    const catalog = webCatalog(locale);
    for (const platform of ["darwin", "linux", "win32"]) {
      build({ displayName: "GOAT 2", platform, startHost() {}, restartHost() {}, zoomMain() {}, runMainContentsCommand() {}, keepOnTop }, (id) => catalog["desktop." + id] ?? "").forEach(visit);
    }
  }
  assert.deepEqual(unnamed, []);
});

test("Korean tray and quit dialog use received strings", () => {
  const renderTray = trayMenuTemplate as unknown as (menu: object, actions: object, platform: string, translator: typeof t) => Array<{ label?: string }>;
  const menu = renderTray({ needsYou: 2, running: 0, recentThreads: [] }, { inbox() {}, openThread() {}, openBot() {}, stopAllComputerUse() {}, openApp() {}, newThread() {}, quit() {} }, "linux", t);
  assert.equal(menu[0]?.label, "확인이 필요해요 2");
  const renderQuit = quitDialogText as unknown as (prompt: object, translator: typeof t) => { message: string };
  assert.equal(renderQuit({ kind: "count", busyThreads: 2 }, t).message, "이 Mac에서 실행 중인 스레드 2개가 중단돼요");
});

test("Korean update dialog uses received strings", async () => {
  const boxes: Array<{ title?: string }> = [];
  const state = { ...initialState("1.0.0", "latest"), status: "available" as const, availableVersion: "1.1.0" };
  await checkForUpdatesFromMenu({ displayName: "GOAT 2", updates: { check: async () => ({ checked: true, state }), download: async () => ({ accepted: true, completed: true, state }), install: async () => ({ accepted: true, completed: true, state }) }, showMessageBox: async (box) => { boxes.push(box); return { response: 1 }; }, translate: t } as Parameters<typeof checkForUpdatesFromMenu>[0]);
  assert.equal(boxes[0]?.title, korean.updateAvailable);
});

test("desktop catalog rejects untrusted IDs, wrong values and placeholder mismatches atomically", async () => {
  const { desktopText, setDesktopUiStrings } = await import("./i18n/desktopText.ts");
  assert.equal(setDesktopUiStrings({ locale: "ko", strings: { trayNeedsYouOther: "확인이 필요해요 {count}" } }), true);
  assert.equal(desktopText("trayNeedsYouOther", { count: 3 }), "확인이 필요해요 3");
  assert.equal(setDesktopUiStrings({ locale: "ko", strings: { trayNeedsYouOther: "확인이 필요해요", unknown: "x" } }), false);
  assert.equal(setDesktopUiStrings({ locale: "ko", strings: { file: "x".repeat(4097) } }), false);
  assert.equal(setDesktopUiStrings({ locale: "ko", strings: { file: 1 } }), false);
  assert.equal(setDesktopUiStrings({ locale: "xx", strings: { file: "x" } }), false);
  assert.equal(desktopText("trayNeedsYouOther", { count: 3 }), "확인이 필요해요 3");
  assert.equal(setDesktopUiStrings({ locale: "en", strings: {} }), true);
});

test("validated renderer payload localizes native tray, dialog and update menu together", async () => {
  const { setDesktopUiStrings } = await import("./i18n/desktopText.ts");
  assert.equal(setDesktopUiStrings({ locale: "ko", strings: {
    file: "파일", trayNeedsYouOther: "확인이 필요해요 {count}", quitCountOther: "이 Mac에서 실행 중인 스레드 {count}개가 중단돼요", updateAvailable: "업데이트가 있어요",
  } }), true);
  try {
    const native = await import("./i18n/desktopText.ts");
    const source = readFileSync(new URL("./window/DesktopApplicationMenu.ts", import.meta.url), "utf8");
    const js = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } }).outputText;
    const exports: Record<string, unknown> = {};
    runInNewContext(js, { exports, require: (id: string) => id === "electron" ? { Menu: {}, webContents: {} } : native });
    const build = exports.buildApplicationMenuTemplate as (actions: object) => Array<{ label?: string }>;
    assert.equal(build({ displayName: "GOAT 2", platform: "linux", startHost() {}, restartHost() {}, zoomMain() {}, runMainContentsCommand() {} })[0]?.label, "파일");
    const actions = { inbox() {}, openThread() {}, openBot() {}, stopAllComputerUse() {}, openApp() {}, newThread() {}, quit() {} };
    assert.equal(trayMenuTemplate({ needsYou: 2, running: 0, recentThreads: [] }, actions, "linux")[0]?.label, "확인이 필요해요 2");
    assert.equal(quitDialogText({ kind: "count", busyThreads: 2 }).message, "이 Mac에서 실행 중인 스레드 2개가 중단돼요");
    const boxes: Array<{ title?: string }> = [];
    const state = { ...initialState("1.0.0", "latest"), status: "available" as const, availableVersion: "1.1.0" };
    await checkForUpdatesFromMenu({ displayName: "GOAT 2", updates: { check: async () => ({ checked: true, state }), download: async () => ({ accepted: true, completed: true, state }), install: async () => ({ accepted: true, completed: true, state }) }, showMessageBox: async (box) => { boxes.push(box); return { response: 1 }; } });
    assert.equal(boxes[0]?.title, "업데이트가 있어요");
  } finally { setDesktopUiStrings({ locale: "en", strings: {} }); }
});

test("only an accepted catalog update notifies native consumers", async () => {
  const { setDesktopUiStrings, subscribeDesktopUiStrings } = await import("./i18n/desktopText.ts");
  let calls = 0;
  const unsubscribe = subscribeDesktopUiStrings(() => { calls += 1; });
  try {
    assert.equal(setDesktopUiStrings({ locale: "ko", strings: { file: "파일" } }), true);
    assert.equal(setDesktopUiStrings({ locale: "ko", strings: { unknown: "x" } }), false);
    assert.equal(calls, 1);
  } finally { unsubscribe(); setDesktopUiStrings({ locale: "en", strings: {} }); }
  assert.equal(calls, 1);
});

test("all nine catalogs also produce accepted payloads with the Windows and Linux tray notice", async () => {
  const { DESKTOP_TEXT_EN, setDesktopUiStrings } = await import("./i18n/desktopText.ts");
  const machineWord = /\{(machineNoun|machineObj|machineSubj|machinePrep|machineGen|machineMid|machineEnd|thisMachine|ThisMachine)\}/g;
  try {
    for (const locale of ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]) {
      const catalog = webCatalog(locale);
      const strings = Object.fromEntries(Object.keys(DESKTOP_TEXT_EN).map((id) => [id, catalog[`desktop.${id}`]?.replace(machineWord, "PC")]));
      // Windows and Linux send the system tray notice instead (apps/web/src/desktop/useDesktopStrings.ts).
      strings.residencyNotice = catalog["residency.firstCloseNoticeTray"];
      assert.equal(setDesktopUiStrings({ locale, strings }), true, locale + " (tray notice)");
    }
  } finally { setDesktopUiStrings({ locale: "en", strings: {} }); }
});

test("the English fallback names this computer and its tray as the host platform does (P2-I18N-01)", () => {
  const source = readFileSync(new URL("./i18n/desktopText.ts", import.meta.url), "utf8");
  const js = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } }).outputText;
  const fallback = (platform: string | null): Record<string, string> => {
    const exports: Record<string, unknown> = {};
    runInNewContext(js, { exports, module: { exports }, ...(platform === null ? {} : { process: { platform } }) });
    return exports.DESKTOP_TEXT_EN as Record<string, string>;
  };
  assert.equal(fallback("darwin").quitCountOne, "{count} thread running on this Mac will stop");
  assert.equal(fallback("darwin").residencyNotice, "GOAT is still running in the menu bar · Change in Settings");
  assert.equal(fallback("win32").quitCountOther, "{count} threads running on this PC will stop");
  assert.equal(fallback("win32").quitUnknown, "Work running on this PC may stop");
  assert.equal(fallback("win32").residencyNotice, "GOAT is still running in the system tray · Change in Settings");
  assert.equal(fallback("linux").quitUnknown, "Work running on this computer may stop");
  assert.equal(fallback("linux").residencyNotice, "GOAT is still running in the system tray · Change in Settings");
  // The web app imports this module for its ids, where there is no process.
  assert.equal(fallback(null).quitUnknown, "Work running on this Mac may stop");
});

test("all nine catalogs produce payloads accepted by the native validator", async () => {
  const { DESKTOP_TEXT_EN, setDesktopUiStrings } = await import("./i18n/desktopText.ts");
  // The renderer fills the machine word ("Mac", "PC", "computer", with each language's grammar) through t() before it
  // sends (apps/web/src/i18n/machine.ts), so the payload carries only the other placeholders.
  const machineWord = /\{(machineNoun|machineObj|machineSubj|machinePrep|machineGen|machineMid|machineEnd|thisMachine|ThisMachine)\}/g;
  try {
    for (const locale of ["en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"]) {
      const catalog = webCatalog(locale);
      const strings = Object.fromEntries(Object.keys(DESKTOP_TEXT_EN).map((id) => [id, catalog[`desktop.${id}`]?.replace(machineWord, "PC")]));
      assert.equal(setDesktopUiStrings({ locale, strings }), true, locale);
    }
  } finally { setDesktopUiStrings({ locale: "en", strings: {} }); }
});

test("host startup diagnostics retain their PID and follow the active language", async () => {
  const { localizeHostBlocked, setDesktopUiStrings } = await import("./i18n/desktopText.ts");
  const original = "host pid 42 answers but its host.json has no token";
  assert.equal(localizeHostBlocked(original), original);
  assert.equal(setDesktopUiStrings({ locale: "ko", strings: { hostBlockedNoToken: "호스트 PID {pid}에 토큰이 없어요" } }), true);
  try {
    assert.equal(localizeHostBlocked(original), "호스트 PID 42에 토큰이 없어요");
    assert.equal(localizeHostBlocked("unrecognized host error"), "unrecognized host error");
  } finally { setDesktopUiStrings({ locale: "en", strings: {} }); }
});

test("relocalizing retained diagnostics preserves dynamic error details", async () => {
  const { desktopText, relocalizeDesktopText, setDesktopUiStrings, subscribeDesktopUiStrings } = await import("./i18n/desktopText.ts");
  let retained = desktopText("updateCheckReason", { reason: "Error [EACCES]: /tmp/a.b" });
  const unsubscribe = subscribeDesktopUiStrings((previous) => { retained = relocalizeDesktopText(retained, ["updateCheckReason"], previous); });
  try {
    assert.equal(setDesktopUiStrings({ locale: "ko", strings: { updateCheckReason: "업데이트를 확인하지 못했어요: {reason}" } }), true);
    assert.equal(retained, "업데이트를 확인하지 못했어요: Error [EACCES]: /tmp/a.b");
    assert.equal(setDesktopUiStrings({ locale: "ja", strings: { updateCheckReason: "更新を確認できませんでした: {reason}" } }), true);
    assert.equal(retained, "更新を確認できませんでした: Error [EACCES]: /tmp/a.b");
  } finally { unsubscribe(); setDesktopUiStrings({ locale: "en", strings: {} }); }
});

test("desktop menu headings use standard words for each selected locale", () => {
  const locales = { de: ["Bearbeiten", "Ansicht", "Fenster"], ja: ["編集", "表示", "ウインドウ"], fr: ["Édition", "Présentation", "Fenêtre"], es: ["Edición", "Visualización", "Ventana"], zh: ["编辑", "显示", "窗口"], ko: ["편집", "보기", "윈도우"], ru: ["Правка", "Вид", "Окно"], "pt-BR": ["Editar", "Visualizar", "Janela"] };
  for (const [locale, expected] of Object.entries(locales)) {
    const catalog = webCatalog(locale);
    assert.deepEqual([catalog["desktop.edit"], catalog["desktop.view"], catalog["desktop.windowMenu"]], expected, locale);
  }
});

test("rejects oversized renderer dictionaries before reading unknown values", async () => {
  const { DESKTOP_TEXT_EN, setDesktopUiStrings } = await import("./i18n/desktopText.ts");
  const oversized: Record<string, unknown> = {};
  for (let i = 0; i <= Object.keys(DESKTOP_TEXT_EN).length; i++) {
    Object.defineProperty(oversized, `unknown${i}`, { enumerable: true, get() { throw new Error("must not read unknown values"); } });
  }
  assert.equal(setDesktopUiStrings({ locale: "en", strings: oversized }), false);
  const large: Record<string, string> = {};
  for (const [id, value] of Object.entries(DESKTOP_TEXT_EN).slice(0, 80)) large[id] = value + "x".repeat(4096 - value.length);
  assert.equal(setDesktopUiStrings({ locale: "en", strings: large }), false);
});

test("count messages use the active locale's plural rules", async () => {
  const { setDesktopUiStrings } = await import("./i18n/desktopText.ts");
  assert.equal(setDesktopUiStrings({ locale: "ru", strings: {
    quitCountOne: "один {count}", quitCountOther: "несколько {count}",
    residencyQuitOne: "один", residencyQuitOther: "несколько {count}",
  } }), true);
  try {
    assert.equal(quitDialogText({ kind: "count", busyThreads: 21 }).message, "один 21");
    assert.equal(quitDialogText({ kind: "count", busyThreads: 1 }).message, "один 1");
    assert.equal(quitDialogText({ kind: "count", busyThreads: 2 }).message, "несколько 2");
    assert.equal(quitDialogText({ kind: "count", busyThreads: 5 }).message, "несколько 5");
    assert.equal(setDesktopUiStrings({ locale: "ja", strings: { quitCountOne: "one {count}", quitCountOther: "other {count}" } }), true);
    assert.equal(quitDialogText({ kind: "count", busyThreads: 1 }).message, "other 1");
  } finally { setDesktopUiStrings({ locale: "en", strings: {} }); }
});
