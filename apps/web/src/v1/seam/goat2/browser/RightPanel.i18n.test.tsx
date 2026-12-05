// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n/index";
import koJson from "../../../../i18n/translations/ko.json";
import jaJson from "../../../../i18n/translations/ja.json";
import { InlineAudioPreview } from "../../components/files/InlineAudioPreview";
import { GitCommitTextFields } from "../forge/GitCommitTextFields";
import { V1SideChatToggle } from "../sideChat/V1SideChatSurface";
import { PreviewMoreMenu } from "./PreviewMoreMenu";
import { PreviewUnreachable } from "./PreviewUnreachable";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const ko: Record<string, string> = koJson;
const ja: Record<string, string> = jaJson;
let root: Root;
let container: HTMLDivElement;
beforeEach(async () => {
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  setWebLocaleForTest(null);
});
function mount(element: React.ReactNode) {
  act(() => root.render(element));
}
describe("right panel localization", () => {
  it("translates the browser error", () => {
    mount(<PreviewUnreachable url="http://localhost" code={-1} description="ERR_CONNECTION_REFUSED" onReload={() => {}} />);
    expect(container.querySelector("h1")?.textContent).toBe(ko["browser.unreachable.title"]);
  });
  it("translates the browser menu label", () => {
    const noop = () => {};
    mount(<PreviewMoreMenu enabled actions={{ hardReload: noop, openDevTools: noop, zoomIn: noop, zoomOut: noop, resetZoom: noop, toggleAudioMuted: noop }} zoomFactor={1} audioMuted={false} deviceToolbarVisible={false} onToggleDeviceToolbar={noop} />);
    expect(container.querySelector("button")?.getAttribute("aria-label")).toBe(ko["browser.preview.menuAria"]);
  });
  it("translates git commit fields", () => {
    mount(<GitCommitTextFields enabled={false} message="" onMessage={() => {}} title="" onTitle={() => {}} needsTitle />);
    expect(container.querySelector("textarea")?.getAttribute("aria-label")).toBe(ko["forge.commitMessage"]);
  });
  it("translates the unavailable audio message", () => {
    mount(<InlineAudioPreview name="sound" />);
    expect(container.querySelector("[data-audio-state=unavailable]")?.textContent).toContain(ko["files.audioUnavailable"]);
  });
  it("translates the side chat toggle", () => {
    mount(<V1SideChatToggle pressed={false} onToggle={() => {}} />);
    expect(container.querySelector("button")?.getAttribute("aria-label")).toBe(ko["sideChat.toggleAria"]);
  });
  it("translates the browser error in Japanese", async () => {
    await loadWebLocale("ja");
    setWebLocaleForTest("ja");
    mount(<PreviewUnreachable url="http://localhost" code={-1} description="ERR_CONNECTION_REFUSED" onReload={() => {}} />);
    expect(container.querySelector("h1")?.textContent).toBe(ja["browser.unreachable.title"]);
  });
});
