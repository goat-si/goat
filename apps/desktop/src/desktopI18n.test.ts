import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { test } from "node:test";
import { runInNewContext } from "node:vm";
import ts from "typescript";
import { trayMenuTemplate } from "./tray/trayMenu.ts";
import { quitDialogText } from "./quitPrompt.ts";
import { checkForUpdatesFromMenu } from "./updates/menuUpdateCheck.ts";
import { initialState } from "./updates/updateMachine.ts";

const korean: Record<string, string> = {
  file: "파일", trayNeedsYou: "확인이 필요해요 {count}", quitCountOther: "이 Mac에서 실행 중인 스레드 {count}개가 중단돼요",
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
