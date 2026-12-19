// @vitest-environment jsdom
// goat-viz in the bot chat: a fenced live-html page or chart-json chart in a bot reply draws as the thread view draws
// it (LiveVisualWebView / NativeChartCard), never as a code block.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: (props: { children?: ReactNode; className?: string }) => <div data-class={props.className}>{props.children}</div>,
  Text: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../native/SelectableMarkdownText", () => ({
  SelectableMarkdownText: (props: { markdown: string }) => <p data-markdown="">{props.markdown}</p>,
}));
vi.mock("../threads/LiveVisualWebView", () => ({
  LiveVisualWebView: (props: { id: string; html: string; isFinal: boolean; mode?: string; onFollowUp?: (prompt: string, title?: string) => void }) => (
    <div data-visual={props.id} data-final={String(props.isFinal)} data-mode={props.mode} data-follow-up={String(props.onFollowUp !== undefined)}>
      {props.html}
      {/* Stands in for the page's goat-viz followUp bridge message. */}
      <button type="button" data-follow-up-button="" onClick={() => props.onFollowUp?.("Show March in detail", "March")} />
    </div>
  ),
}));
vi.mock("../threads/NativeChartCard", () => ({
  NativeChartCard: (props: { rawJson: string; isFinal: boolean; title?: string }) => (
    <div data-chart={props.title ?? ""} data-final={String(props.isFinal)}>
      {props.rawJson}
    </div>
  ),
}));
vi.mock("../genui", () => ({
  GenUiCardHost: (props: {
    code: string;
    isFinal: boolean;
    onFollowUp?: (prompt: string) => void;
    onComposerPrefill?: (command: string) => void;
  }) => (
    <div data-genui="" data-final={String(props.isFinal)}>
      {props.code}
      <button type="button" data-genui-follow-up="" onClick={() => props.onFollowUp?.("Review the release")} />
      <button type="button" data-genui-prefill="" onClick={() => props.onComposerPrefill?.("pnpm test")} />
    </div>
  ),
}));
vi.mock("../files/FileMarkdownPreview", () => ({
  useMarkdownPreviewStyles: () => ({ nativeTextStyle: { linkColor: "#0a84ff" } }),
}));
vi.mock("../../lib/useUniwindTheme", () => ({
  useUniwindTheme: () => ({ "--color-foreground": "#111", "--color-danger-foreground": "#c00" }),
}));
vi.mock("../settings/appearance/useScaledTextRole", () => ({
  useScaledTextRole: () => ({ fontSize: 16, lineHeight: 22 }),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/markdown/markdownMediaRenderer", () => ({
  createMarkdownMediaRenderer: () => () => null,
}));
vi.mock("../../lib/environmentMediaUri", () => ({ readMobileMediaConnection: () => undefined }));
vi.mock("../../native/useMarkdownImageSource", () => ({
  useMarkdownImageSource: () => async () => null,
}));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: { get: () => [] } }));
vi.mock("../../state/threads", () => ({ environmentThreadShells: { threadRefsAtom: {} } }));
vi.mock("../../lib/markdownLinkIcons", () => ({ markdownLinkIcon: () => null }));
vi.mock("../../lib/openExternalUrl", () => ({ tryOpenExternalUrl: async () => true }));
vi.mock("./goatBotLinkActions", () => ({ showGoatBotLinkActions: () => {} }));

import { GoatBotMarkdown } from "./GoatBotMarkdown";

let unmount: (() => Promise<void>) | null = null;
afterEach(async () => {
  await unmount?.();
  unmount = null;
});

async function draw(element: ReactNode) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(element));
  // The visual renderers load lazily, as in the thread view.
  for (let tick = 0; tick < 5; tick++) await act(async () => await new Promise((resolve) => setTimeout(resolve, 0)));
  unmount = () => act(async () => root.unmount());
  return container;
}

const base = { environmentId: null, onSelectThread: () => {} };
const reply = [
  "Sales this week:",
  "",
  "```live-html wide",
  '<div class="viz-card">chart</div>',
  "```",
  "",
  "```chart-json title=\"Orders\"",
  '{"type":"bar"}',
  "```",
  "",
  "Up **12%**.",
].join("\n");

it("draws a reply's live-html page and chart-json chart in place, between its words", async () => {
  const view = await draw(<GoatBotMarkdown {...base} text={reply} visualScopeId="goat-bot:a-1" />);
  const visual = view.querySelector<HTMLElement>("[data-visual]");
  expect(visual?.dataset.visual).toBe("goat-bot:a-1:live-html:18");
  expect(visual?.dataset.final).toBe("true");
  expect(visual?.dataset.mode).toBe("wide");
  expect(visual?.textContent).toBe('<div class="viz-card">chart</div>');
  const chart = view.querySelector<HTMLElement>("[data-chart]");
  expect(chart?.dataset.chart).toBe("Orders");
  expect(chart?.textContent).toBe('{"type":"bar"}');
  const prose = [...view.querySelectorAll("[data-markdown]")].map((node) => node.textContent?.trim());
  expect(prose).toEqual(["Sales this week:", "Up **12%**."]);
  // The visual is never also shown as its code.
  expect(view.textContent?.match(/live-html|chart-json/g) ?? []).toEqual([]);
});

it("keeps drawing a page whose fence is still open while the reply streams", async () => {
  const view = await draw(
    <GoatBotMarkdown {...base} text={"Building it:\n\n```live-html\n<div>part"} streaming visualScopeId="goat-bot:live" />,
  );
  const visual = view.querySelector<HTMLElement>("[data-visual]");
  expect(visual?.dataset.final).toBe("false");
  expect(visual?.textContent).toBe("<div>part");
});

it("leaves a reply without a visual to the Markdown renderer whole", async () => {
  const view = await draw(<GoatBotMarkdown {...base} text={"Plain **reply** with ```html\n<b>code</b>\n```"} />);
  expect(view.querySelector("[data-visual]")).toBeNull();
  expect(view.querySelectorAll("[data-markdown]")).toHaveLength(1);
});

it("sends a live-html visual's follow-up button to the bot as a message", async () => {
  const sent: string[] = [];
  const view = await draw(
    <GoatBotMarkdown {...base} text={reply} visualScopeId="goat-bot:a-2" onVisualFollowUp={(prompt) => sent.push(prompt)} />,
  );
  const visual = view.querySelector<HTMLElement>("[data-visual]");
  expect(visual?.dataset.followUp).toBe("true");
  await act(async () => visual?.querySelector<HTMLButtonElement>("[data-follow-up-button]")?.click());
  expect(sent).toEqual(["Show March in detail"]);
});

it("offers no follow-up when the chat cannot send", async () => {
  const view = await draw(<GoatBotMarkdown {...base} text={reply} visualScopeId="goat-bot:a-3" />);
  expect(view.querySelector<HTMLElement>("[data-visual]")?.dataset.followUp).toBe("false");
});

it("draws GenUI in place and wires follow-up and composer prefill only to explicit gestures", async () => {
  const followUp: string[] = [];
  const prefill: string[] = [];
  const payload = JSON.stringify({
    version: 1,
    cardId: "release",
    root: { type: "text", id: "text", text: "Release checks" },
  });
  const view = await draw(
    <GoatBotMarkdown
      {...base}
      text={`Before\n\`\`\`genui\n${payload}\n\`\`\`\nAfter`}
      onVisualFollowUp={(prompt) => followUp.push(prompt)}
      onComposerPrefill={(command) => prefill.push(command)}
    />,
  );
  const card = view.querySelector<HTMLElement>("[data-genui]");
  expect(card?.dataset.final).toBe("true");
  expect(card?.textContent).toContain(payload);
  expect(followUp).toEqual([]);
  expect(prefill).toEqual([]);
  await act(async () => card?.querySelector<HTMLButtonElement>("[data-genui-prefill]")?.click());
  expect(prefill).toEqual(["pnpm test"]);
  expect(followUp).toEqual([]);
  await act(async () => card?.querySelector<HTMLButtonElement>("[data-genui-follow-up]")?.click());
  expect(followUp).toEqual(["Review the release"]);
  expect(prefill).toEqual(["pnpm test"]);
});
