// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ProviderWait } from "@goat2/contracts-rs";
import { __setClientSettingsForTests, getClientSettings } from "../hooks/useSettings";
import { loadWebLocale, setWebLocaleForTest, webT } from "../i18n/index.ts";
import ko from "../i18n/translations/ko.ts";
import { attachmentUploadForEnvironment } from "../lib/attachmentUploadState";
import { transferErrorText } from "../lib/attachmentUploadQueue";
import { changeRequestNoun } from "../components/BranchToolbar.logic";
import { V1Boundary } from "../V1Boundary";
import { saveLiveVoiceProviderKey } from "../voice/liveVoiceByokApi.ts";
import { ComposerPrimaryActionButton } from "./ComposerPrimaryActionButton.tsx";
import { createLargePasteChip } from "./largePaste.ts";
import { stashEntrySnippet, type PromptStashEntry } from "./promptStashStore.ts";
import { presentProviderWait } from "./providerWait.ts";
import { deriveComposerUsageThreshold } from "./usageThreshold.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLDivElement;

beforeEach(async () => {
  Object.defineProperty(window, "matchMedia", { configurable: true, value: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }) });
  globalThis.ResizeObserver ??= class { observe() {} unobserve() {} disconnect() {} } as never;
  // jsdom lays nothing out, so a range has no size to compare.
  Range.prototype.getBoundingClientRect ??= () => new DOMRect();
  await loadWebLocale("ko");
  setWebLocaleForTest("en");
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.unstubAllGlobals();
});

const render = (node: ReactNode) => act(async () => root.render(<V1Boundary>{node}</V1Boundary>));
const korean = () => act(async () => setWebLocaleForTest("ko"));
/** Every text and accessible name on the page, popups included (without the word joiner Base UI adds to a live region). */
const words = () => {
  const out: string[] = [];
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  while (walk.nextNode()) out.push(walk.currentNode.textContent ?? "");
  for (const element of document.body.querySelectorAll("[aria-label],[placeholder]")) {
    out.push(element.getAttribute("aria-label") ?? "", element.getAttribute("placeholder") ?? "");
  }
  return out.map((text) => text.replaceAll("\u2060", ""));
};
/** The page says each English text now, and its Korean one (and none of the English) after the language changes. */
async function follows(node: ReactNode, pairs: ReadonlyArray<readonly [english: string, korean: string]>) {
  await render(node);
  const english = words();
  for (const [text] of pairs) expect(english).toContain(text);
  await korean();
  const translated = words();
  for (const [text, expected] of pairs) {
    expect(translated).toContain(expected);
    expect(translated).not.toContain(text);
  }
}
it("updates the voice and send button names when the language changes", async () => {
  await follows(<ComposerPrimaryActionButton mode="live" />, [["Start Live Voice", "라이브 음성 시작"]]);
  setWebLocaleForTest("en");
  await follows(<ComposerPrimaryActionButton mode="send" />, [["Send", ko["composer.send.label"]]]);
});

it("texts made outside a component", async () => {
  const usage = { state: "value", stale: false, exhausted: false, remainingPercent: 10, label: "Codex", resetsAt: "2026-12-24T13:07:42.000Z" } as never;
  const wait = { state: "silent", runId: "r", since: "2026-12-24T13:07:42.000Z" } as ProviderWait;
  const entry = { id: "s", createdAt: "", prompt: "", largePastes: [createLargePasteChip("a\nb"), createLargePasteChip("c\nd")] } as PromptStashEntry;
  const cancelled = () => attachmentUploadForEnvironment({ status: "ready", environmentId: "a" as never, attachmentId: "x" }, "b" as never);
  const resets = (locale: string, hour12?: boolean) => new Date("2026-12-24T13:07:42.000Z").toLocaleString(locale, hour12 === undefined ? {} : { hour12 });

  expect(changeRequestNoun("merge request", webT)).toBe("merge request");
  expect(stashEntrySnippet(entry)).toBe("(2 pasted text blocks)");
  expect(stashEntrySnippet({ ...entry, largePastes: [] })).toBe("(empty)");
  expect(cancelled()).toMatchObject({ reason: "Upload cancelled" });
  expect(["Upload failed", "Upload timed out", "Upload rejected (413)"].map(transferErrorText)).toEqual(["Upload failed", "Upload timed out", "Upload rejected (413)"]);
  await expect(saveLiveVoiceProviderKey("openai" as never, "k", async () => new Response("{}", { status: 500 }))).rejects.toThrow(/^(Host is offline|Failed to save API key \(500\))$/);

  setWebLocaleForTest("ko");
  expect(changeRequestNoun("merge request", webT)).toBe(ko["forge.mrSingular"]);
  expect(stashEntrySnippet(entry)).toBe("(붙여넣은 텍스트 2개)");
  expect(stashEntrySnippet({ ...entry, largePastes: [] })).toBe("(비어 있음)");
  expect(cancelled()).toMatchObject({ reason: "업로드를 취소했어요" });
  expect(["Upload failed", "Upload timed out", "Upload rejected (413)", "disk full"].map(transferErrorText)).toEqual([ko["composer.uploadFailed"], "업로드 시간이 초과됐어요", "업로드가 거부됐어요 (413)", "disk full"]);
  await expect(saveLiveVoiceProviderKey("openai" as never, "k", async () => new Response("{}", { status: 500 }))).rejects.toThrow(/^(호스트가 오프라인이에요|API 키를 저장하지 못했어요 \(500\))$/);
  expect(deriveComposerUsageThreshold(usage, "ko")?.detail).toContain(resets("ko"));
  expect(presentProviderWait(wait, undefined, undefined, "ko")?.detail).toContain("오후");

  // The time format setting decides the clock, as it does for every other time in the app.
  const settings = __setClientSettingsForTests({ ...getClientSettings(), timestampFormat: "24-hour" });
  try {
    expect(deriveComposerUsageThreshold(usage, "ko")?.detail).toContain(resets("ko", false));
  } finally {
    settings[Symbol.dispose]();
  }
});
