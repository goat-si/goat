// discipline-allow: test-bloat-ratio What the suites of GOAT Apps on a real host share, in a browser and in the window of the desktop app. It drives crates/goat2-host and apps/web together, and apps/desktop with the views of apps.
// The public apps at their pinned commits, a window with GOAT in it, and the pages of apps in that window.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test as base, type Browser, type BrowserContextOptions, type ElectronApplication, type Frame, type Page, type WebSocketRoute } from "@playwright/test";
import { AppsRig, type AgentAnswer } from "./goatAppsHost.ts";
import { personAt } from "./person.ts";

export type App = { readonly id: string; readonly name: string; readonly repoUrl: string; readonly commitSha: string };
/** GOAT2_E2E_CANVAS=<commit> tries another GOAT Canvas before it is pinned. */
export const CANVAS: App = { id: "goat-canvas", name: "GOAT Canvas", repoUrl: "https://github.com/goat-si/goat-canvas", commitSha: process.env.GOAT2_E2E_CANVAS ?? "9559ecbf28202a21d410ec4f3f15d07d703df015" };
export const NOVEL: App = { id: "goat-novel", name: "GOAT Novel", repoUrl: "https://github.com/goat-si/goat-novel", commitSha: "f6771f11af89dc5630ec8436922c156a30ba5992" };
const SHOTS = join(import.meta.dirname, "../.results/goat-apps-shots");

/**
 * GOAT2_E2E_WINDOW=electron shows the same cases in the window of the desktop app, whose host they then use.
 * GOAT2_E2E_VIEWS=1 gives the apps of threads a view of their own there instead of an iframe.
 */
const inElectron = process.env.GOAT2_E2E_WINDOW === "electron";
export const inViews = inElectron && process.env.GOAT2_E2E_VIEWS === "1";
const desktopEnv = { ...(process.env.DISPLAY && { DISPLAY: process.env.DISPLAY }), ...(inViews && { GOAT2_APP_PAGE_VIEWS: "1" }) };
let desktop: ElectronApplication | undefined;
/** The person at this window. */
export const person = (page: Page) => personAt(page, inViews ? desktop : undefined);
export const test = base.extend<{ rig: AppsRig }>({
  rig: async ({}, use) => {
    const rig = new AppsRig(process.env.GOAT2_E2E_BESIDE ? "beside" : "run");
    await (inElectron ? rig.startDesktop(desktopEnv) : rig.start());
    desktop = rig.desktop;
    await use(rig);
    await rig.stop();
  },
  ...(inElectron && { page: async ({ rig }: { rig: AppsRig }, use: (page: Page) => Promise<void>) => {
    const window = await rig.desktop?.firstWindow();
    if (!window) throw new Error("the desktop app has no window");
    await use(window);
  } }),
});

export async function install(rig: AppsRig, ...apps: readonly App[]) {
  for (const { repoUrl, commitSha } of apps) {
    expect((await rig.rpc("install_github", { repoUrl, commitSha })).json).toMatchObject({ app: { source: { commitSha } } });
  }
}

interface AppStorage {
  getWithRev(key: string): Promise<{ value: string; rev: number } | null>;
  set(key: string, value: string, options: object): Promise<{ rev: number }>;
  keys(prefix: string): Promise<string[]>;
}
declare global {
  interface Window { goat: { storage: AppStorage } }
}

export async function goat(page: Page, rig: AppsRig) {
  if (!rig.desktop) {
    await page.addInitScript((config) => { if (window === window.top) Object.assign(window, { goat2Host: config }); }, rig.windowConfig);
    await page.goto(rig.webUrl);
  }
  await page.getByRole("button", { name: /Continue without signing in|로그인 없이/ }).click();
  await page.locator("[data-rail-apps]").waitFor();
}
/**
 * Takes the host away from the window and gives it back. The desktop app starts another host by itself and loads its window
 * again for it, so there the window loses only the connection, with and without a word. To be called before goat().
 */
export async function connectionOf(page: Page, rig: AppsRig) {
  if (!rig.desktop) return { end: (signal: "SIGTERM" | "SIGKILL") => rig.stopHost(signal), back: () => rig.startHost() };
  let isCut = false;
  const sides = new Set<WebSocketRoute>();
  await page.routeWebSocket(/\/ws/, (socket) => {
    if (isCut) return void socket.close();
    sides.add(socket).add(socket.connectToServer());
  });
  await page.reload();
  return {
    async end(signal: "SIGTERM" | "SIGKILL") {
      isCut = true;
      await Promise.all([...sides].map((side) => side.close({ code: signal === "SIGTERM" ? 1001 : 4000 }).catch(() => undefined)));
      sides.clear();
    },
    async back() { isCut = false; },
  };
}
export async function newWindow(browser: Browser, rig: AppsRig, options: BrowserContextOptions = {}) {
  const page = await (await browser.newContext({ viewport: { width: 1440, height: 900 }, ...options })).newPage();
  await goat(page, rig);
  return page;
}
/** Waits until the window has drawn what it shows. An app has a process of its own, and a click goes to it by what was drawn last. */
export const drawn = (page: Page) => page.evaluate(() => new Promise<void>((done) => { requestAnimationFrame(() => { requestAnimationFrame(() => { done(); }); }); }));
export const hub = (page: Page) => page.locator("[data-rail-apps]").click();
/** The page of the app on screen. GOAT keeps those of other threads, where nobody reaches them. */
export const frameSelector = (app: App) => '.goat-app-iframe[data-goat-app-frame="' + app.id + '"]:not([inert] *)';
/** The page of the app itself, which a host may wrap in a page of its own. */
export const frameOf = (page: Page, app: App) => pageIn(page, frameSelector(app) + '[data-shown="true"]');
export async function pageIn(page: Page, selector: string, state: "visible" | "attached" = "visible"): Promise<Frame> {
  await page.locator(selector).first().waitFor({ state });
  // An app with the network permission or rows in the sidebar stays in an iframe there.
  if (await page.locator(selector).first().evaluate((element) => element.tagName !== "IFRAME")) return inView(page);
  const outer = await (await page.locator(selector).first().elementHandle())?.contentFrame();
  if (!outer) throw new Error("the app has no frame");
  let found: Frame | undefined;
  await expect.poll(async () => {
    for (const frame of [outer, ...outer.childFrames()]) if (await frame.evaluate(() => "goat" in window)) found = frame;
    return found !== undefined;
  }).toBe(true);
  if (!found) throw new Error("the app has no page of its own");
  return found;
}
/** The app in the view that the desktop app draws now. Main may have put it away for a moment. */
async function inView(page: Page): Promise<Frame> {
  const app = desktop;
  if (!app) throw new Error("the desktop app has not started");
  let found: Frame | undefined;
  await expect.poll(async () => {
    const urls = await app.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().flatMap((win) => win.contentView.children)
      .filter((view) => view.getVisible()).map((view) => (view as Electron.WebContentsView).webContents?.getURL()));
    const drawn = page.context().pages().filter((each) => each !== page && urls.includes(each.url()));
    found = (await appFrames(drawn))[0];
    return drawn.length === 1 && found !== undefined;
  }).toBe(true);
  if (!found) throw new Error("the app has no page of its own");
  return found;
}
/** The pages of apps, on screen or not. */
export async function appFrames(pages: readonly Page[]): Promise<Frame[]> {
  const frames = pages.flatMap((each) => each.frames());
  const isApp = await Promise.all(frames.map((frame) => frame.evaluate(() => window !== window.top && "goat" in window).catch(() => false)));
  return frames.filter((_frame, n) => isApp[n]);
}
export async function openTab(page: Page, app: App): Promise<Frame> {
  await hub(page);
  await page.locator('[data-sidebar-app="' + app.id + '"]').click();
  return ready(await frameOf(page, app), app);
}
/** Chooses a thread in the list, where those without news are in a section that starts folded. */
export async function show(page: Page, title: string) {
  const list = page.getByRole("region", { name: "Threads", exact: true });
  const row = list.getByText(title, { exact: true }).first(), folded = list.getByRole("button", { name: /^Threads \d+$/, expanded: false });
  await row.or(folded).first().waitFor();
  if (!await row.isVisible()) await folded.click();
  await row.click();
}
export async function ready(frame: Frame, app: App) {
  await frame.locator(app.id === CANVAS.id ? '[data-layer-id="demo-hero"]' : ".app").first().waitFor();
  return frame;
}
export async function shot(page: Page, name: string) {
  mkdirSync(SHOTS, { recursive: true });
  await page.screenshot({ path: join(SHOTS, name + ".png"), animations: "disabled" });
}
export const canvasSaved = (frame: Frame) => expect(frame.getByTestId("save-status")).toHaveText("Saved");

export const stored = (frame: Frame, key: string) => frame.evaluate((name) => window.goat.storage.getWithRev(name), key);
export const storedKeys = (frame: Frame, prefix = "") => frame.evaluate((start) => window.goat.storage.keys(start), prefix);
export const said = (answer: AgentAnswer | undefined) => (answer ? answer.path + " " + answer.text : "no answer");

/** Changes the text of a layer the way a person does. */
export async function retype(frame: Frame, old: string | RegExp, text: string) {
  const layer = frame.locator("[data-layer-id]", { hasText: old }).last();
  await layer.dblclick({ force: true });
  await frame.page().keyboard.press("ControlOrMeta+a");
  await frame.page().keyboard.insertText(text);
  await frame.page().keyboard.press("Enter");
}

/** A small app in a folder of its own, for what the public apps do not do. */
export function localApp(rig: AppsRig, id: string, change: (manifest: Record<string, any>) => void = () => {}) {
  const path = join(rig.dir, "apps", id);
  mkdirSync(join(path, "dist"), { recursive: true });
  const manifest: Record<string, any> = {
    schemaVersion: 1, id, slug: id.replaceAll("-", "_"), name: "Notes " + id, description: "Notes of this test.", version: "0.1.0", minGoatVersion: "0.1.5", level: 1,
    runtime: { entry: "dist/index.html", bundleMaxBytes: 1_000_000, wasm: false },
    ui: { slots: ["rail", "sidebar", "right_dock", "tab"], defaultSlot: "right_dock", icon: "apps" },
    permissions: { storage: true, composerChip: true, network: false, localAgent: true, bots: false, externalAcp: false },
    mcp: { namespace: "app." + id.replaceAll("-", "_"), tools: [{ name: "echo", description: "Says it back.", readOnly: true, inputSchema: { type: "object", properties: { text: { type: "string" } }, additionalProperties: false } }] },
  };
  change(manifest);
  writeFileSync(join(path, "goat-app.json"), JSON.stringify(manifest));
  writeFileSync(join(path, "dist/index.html"), "<!doctype html><title>Notes</title><main class='app'>Notes</main><script>goat.tools.handle('echo', args => ({ said: args.text }))</script>");
  return { path, edit: (file: string, next: (text: string) => string) => writeFileSync(join(path, file), next(readFileSync(join(path, file), "utf8"))) };
}
