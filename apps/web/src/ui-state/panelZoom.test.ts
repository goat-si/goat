// @vitest-environment jsdom
// Cmd/Ctrl with +, - or 0 zooms the right panel's Browser or Artifact tab while focus (or the last press) is in it, and
// is left to the app everywhere else.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { artifactZoomKey, artifactZooms } from "../artifacts/artifactZoom.ts";
import { subscribePreviewAction } from "../components/preview/previewActionBus.ts";
import { matchPaneChord } from "../split/paneChords.ts";
import { installPanelZoom, zoomChord } from "./panelZoom.ts";

const chord = (init: Partial<KeyboardEventInit> & { key: string }) => new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
const KEY = artifactZoomKey("thread-1", "", "art_1");
const actions: string[] = [];
const tabs: Array<string | undefined> = [];
const cleanups: Array<() => void> = [];
let request: ((direction: "in" | "out" | "reset") => boolean) | null = null;

function install(options: { browserZoom?: boolean; claimed?: (event: KeyboardEvent) => boolean } = {}) {
  vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
  cleanups.push(installPanelZoom({
    browserZoom: options.browserZoom ?? true,
    claimedByKeybinding: options.claimed ?? (() => false),
    onZoomRequest: (handler) => { request = handler; return () => { request = null; }; },
  }));
}

function panel(content: string): HTMLElement {
  const host = document.createElement("div");
  host.setAttribute("data-preview-panel-mode", "inline");
  host.innerHTML = `<div role="tablist"><button id="tab">Tab</button></div>${content}`;
  document.body.append(host);
  return host;
}
const BROWSER = '<div data-preview-view data-browser-runtime-tab="tab-1" data-goat2-browser-tab="tab-1"><input id="address"></div>';
const ARTIFACT = `<div data-artifact-viewer data-artifact-zoom-key="${KEY.replaceAll('"', "&quot;")}"><button id="more">More</button><div id="body" tabindex="-1"></div><iframe id="frame"></iframe></div>`;

function press(target: Element | null, init: Partial<KeyboardEventInit> & { key: string }): boolean {
  const event = chord({ metaKey: true, ...init });
  (target ?? document.body).dispatchEvent(event);
  return event.defaultPrevented;
}
const focus = (id: string) => { const el = document.getElementById(id); el?.focus(); return el; };

beforeEach(() => { cleanups.push(subscribePreviewAction((action, tab) => { actions.push(action); tabs.push(tab); })); });
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  actions.length = 0;
  tabs.length = 0;
  document.body.innerHTML = "";
  artifactZooms.step(KEY, "reset", false);
  vi.restoreAllMocks();
});

describe("zoomChord", () => {
  it("reads +, = , - and 0 from the number row and the keypad, with Cmd on macOS and Ctrl elsewhere", () => {
    for (const [init, direction] of [
      [{ key: "=", code: "Equal" }, "in"], [{ key: "+", code: "Equal", shiftKey: true }, "in"], [{ key: "+", code: "NumpadAdd" }, "in"],
      [{ key: "-", code: "Minus" }, "out"], [{ key: "-", code: "NumpadSubtract" }, "out"],
      [{ key: "0", code: "Digit0" }, "reset"], [{ key: "0", code: "Numpad0" }, "reset"],
      [{ key: "à", code: "Digit0" }, "reset"],
    ] as const) {
      expect(zoomChord(chord({ ...init, metaKey: true }), "MacIntel")).toBe(direction);
      expect(zoomChord(chord({ ...init, ctrlKey: true }), "Win32")).toBe(direction);
      expect(zoomChord(chord({ ...init, ctrlKey: true }), "MacIntel")).toBeNull();
      expect(zoomChord(chord({ ...init }), "MacIntel")).toBeNull();
      expect(zoomChord(chord({ ...init, metaKey: true, altKey: true }), "MacIntel")).toBeNull();
      expect(zoomChord(chord({ ...init, metaKey: true, isComposing: true }), "MacIntel")).toBeNull();
    }
    expect(zoomChord(chord({ key: "1", code: "Digit1", metaKey: true }), "MacIntel")).toBeNull();
    expect(zoomChord(chord({ key: ")", code: "Digit0", metaKey: true, shiftKey: true }), "MacIntel")).toBeNull();
  });
});

describe("installPanelZoom", () => {
  it("zooms the Browser tab from its address bar and the tab strip, and keeps the chord from the app", () => {
    install();
    panel(BROWSER);
    expect(press(focus("address"), { key: "=" })).toBe(true);
    expect(press(focus("tab"), { key: "-" })).toBe(true);
    expect(press(focus("tab"), { key: "0" })).toBe(true);
    expect(actions).toEqual(["zoom-in", "zoom-out", "reset-zoom"]);
  });

  it("zooms the artifact from its header, content and the tab strip, never the browser", () => {
    install();
    panel(ARTIFACT);
    for (const id of ["more", "body", "tab"]) expect(press(focus(id), { key: "=" })).toBe(true);
    expect(artifactZooms.read(KEY).level).toBe(1.5);
    expect(press(focus("body"), { key: "-" })).toBe(true);
    expect(artifactZooms.read(KEY).level).toBe(1.25);
    expect(press(focus("body"), { key: "0" })).toBe(true);
    expect(artifactZooms.read(KEY).level).toBe(1);
    expect(actions).toEqual([]);
  });

  it("leaves the chord to the app in the chat, the sidebar and other panel tabs", () => {
    install();
    panel('<div data-right-panel="files"><button id="file">File</button></div>');
    document.body.insertAdjacentHTML("beforeend", '<textarea id="composer"></textarea><button id="row" data-sidebar-row>Thread</button>');
    for (const id of ["composer", "row", "file", "tab"]) {
      for (const key of ["=", "+", "-", "0"]) expect(press(focus(id), { key })).toBe(false);
      expect(request?.("in")).toBe(false);
    }
    expect(actions).toEqual([]);
  });

  it("follows the last press when nothing holds focus, and forgets it once focus or a press goes elsewhere", () => {
    install();
    const host = panel(ARTIFACT);
    document.body.insertAdjacentHTML("beforeend", '<p id="chat">Hello</p><textarea id="composer"></textarea>');
    const pointer = (el: Element | null) => el?.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    pointer(document.getElementById("body"));
    expect(press(null, { key: "=" })).toBe(true);
    pointer(document.getElementById("chat"));
    expect(press(null, { key: "=" })).toBe(false);
    pointer(document.getElementById("body"));
    focus("composer")?.blur();
    expect(press(null, { key: "=" })).toBe(false);
    pointer(document.getElementById("body"));
    host.setAttribute("inert", "");
    expect(press(null, { key: "=" })).toBe(false);
    host.removeAttribute("inert");
    host.remove();
    expect(press(null, { key: "=" })).toBe(false);
    expect(artifactZooms.read(KEY).level).toBe(1.1);
  });

  it("answers the desktop's View menu for a focused artifact frame and a focused web page", () => {
    install();
    const host = panel(ARTIFACT);
    focus("frame");
    expect(document.activeElement?.id).toBe("frame");
    expect(request?.("in")).toBe(true);
    expect(artifactZooms.read(KEY).level).toBe(1.1);
    host.remove();
    document.body.insertAdjacentHTML("beforeend", '<div data-preview-viewport="tab-1"><webview id="page" tabindex="0"></webview></div>');
    focus("page");
    expect(request?.("out")).toBe(true);
    expect(actions).toEqual(["zoom-out"]);
  });

  it("names the one Browser tab the chord is for when two are on screen", () => {
    install();
    panel(BROWSER.replace('runtime-tab="tab-1"', 'runtime-tab="left"'));
    panel(BROWSER.replace('runtime-tab="tab-1"', 'runtime-tab="right"').replace('id="address"', 'id="other"'));
    document.body.insertAdjacentHTML("beforeend", '<div data-preview-viewport="page"><webview id="page" tabindex="0"></webview></div>');
    press(focus("address"), { key: "=" });
    press(focus("other"), { key: "=" });
    focus("page");
    request?.("in");
    expect(tabs).toEqual(["left", "right", "page"]);
  });

  it("zooms nothing from a new Browser tab, and leaves a deleted artifact's chord to the window", () => {
    install();
    const host = panel(BROWSER.replace('data-browser-runtime-tab="tab-1" ', ""));
    expect(press(focus("address"), { key: "=" })).toBe(true);
    expect(actions).toEqual([]);
    host.remove();
    panel('<div data-artifact-viewer><button id="gone">Deleted</button></div>');
    expect(press(focus("gone"), { key: "=" })).toBe(false);
  });

  it("keeps the tab while a menu it opened holds the focus, and the window while the chat's does", () => {
    install();
    panel(ARTIFACT);
    document.body.insertAdjacentHTML("beforeend", '<textarea id="composer"></textarea><div role="menu"><button id="item" role="menuitem">Zoom</button></div>');
    focus("more");
    expect(press(focus("item"), { key: "=" })).toBe(true);
    focus("composer");
    expect(press(focus("item"), { key: "=" })).toBe(false);
    expect(artifactZooms.read(KEY).level).toBe(1.1);
  });

  it("leaves a web browser its own zoom for a Browser tab this window cannot zoom", () => {
    install({ browserZoom: false });
    panel(BROWSER);
    expect(press(focus("address"), { key: "=" })).toBe(false);
    expect(actions).toEqual([]);
  });

  it("leaves a chord the person bound, and one another handler took, alone", () => {
    install({ claimed: (event) => event.key === "=" });
    panel(ARTIFACT);
    expect(press(focus("body"), { key: "=" })).toBe(false);
    // Cmd+Shift+= evens split panes out from a capture listener: it wins wherever panes are on screen.
    const equalize = (event: KeyboardEvent) => { if (matchPaneChord(event, "MacIntel")?.kind === "equalize") event.preventDefault(); };
    window.addEventListener("keydown", equalize, true);
    cleanups.push(() => window.removeEventListener("keydown", equalize, true));
    press(focus("body"), { key: "+", code: "Equal", shiftKey: true });
    expect(artifactZooms.read(KEY).level).toBe(1);
  });

  it("stops when it is removed", () => {
    install();
    panel(ARTIFACT);
    cleanups.pop()?.();
    expect(press(focus("body"), { key: "=" })).toBe(false);
    expect(request).toBeNull();
  });
});
