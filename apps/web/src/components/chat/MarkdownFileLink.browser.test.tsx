// W4 (owner report 2026-12-04): an assistant message's inline file/app chip sits on the sentence's text line, at the
// sentence's own line height, in Korean and Latin text and at a narrow width. Rendered by v1's ChatMarkdown with the
// demo host serving the app icon, so the chip is drawn the way an assistant message draws it.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import ChatMarkdown from "../ChatMarkdown";
import { MarkdownFileLink } from "./MarkdownFileLink.tsx";
import { clearAssetUrlCache } from "../../assets/assetUrls.ts";
import { clearLoadedNativeAppLogoCache } from "../../assets/NativeAppLogo.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import { V1Boundary } from "../../V1Boundary";

// ChatMarkdown draws a `.app` path as an app chip only on macOS (ChatMarkdown.tsx:657, as GOAT 1's). The chip is a Mac
// chip, so the page says it is a Mac; on a Linux or Windows runner the path would stay a plain file link without the icon.
Object.defineProperty(navigator, "platform", { value: "MacIntel", configurable: true });

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  clearAssetUrlCache();
  clearLoadedNativeAppLogoCache();
});

/**
 * Parks the Playwright pointer away from the top-left test mount so a resting pointer inherited from an earlier
 * browser test file in the shared Chromium page cannot pre-hover the mounted chip before hover assertions run.
 */
async function parkPointer(): Promise<void> {
  if (document.querySelector('[data-testid="markdown-file-link-pointer-park"]') === null) {
    const spot = document.createElement("div");
    spot.dataset.testid = "markdown-file-link-pointer-park";
    spot.style.cssText = "position:fixed;right:0;bottom:0;width:8px;height:8px;";
    document.body.append(spot);
  }
  await userEvent.hover(page.getByTestId("markdown-file-link-pointer-park"));
}

async function mount(content: ReactNode, width: number): Promise<HTMLElement> {
  const box = document.createElement("div");
  box.style.width = `${width}px`;
  document.body.append(box);
  const root = createRoot(box);
  const client = new HostClient(new FakeHost(demoWorld(), {}), { outbox: memoryStorage(), cache: null, demo: "test" });
  cleanups.push(() => {
    act(() => root.unmount());
    box.remove();
  });
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <V1Boundary>
          {content}
        </V1Boundary>
      </HostProvider>,
    );
  });
  // The demo host serves the bundle's icon, as the real host does for an installed app.
  await expect.poll(() => box.querySelector("img[data-native-app-logo]")).not.toBeNull();
  await document.fonts.ready;
  return box;
}

const canvas = document.createElement("canvas").getContext("2d")!;

interface Glyph {
  readonly baseline: number;
  readonly top: number;
  readonly bottom: number;
}

/** One character's baseline: its glyph box top plus its font's ascent, measured without touching the DOM. */
function glyphAt(node: Text, offset: number): Glyph {
  const range = document.createRange();
  range.setStart(node, offset);
  range.setEnd(node, offset + 1);
  const rect = range.getBoundingClientRect();
  canvas.font = getComputedStyle(node.parentElement!).font;
  return { baseline: rect.top + canvas.measureText("x").fontBoundingBoxAscent, top: rect.top, bottom: rect.bottom };
}

function textNodes(root: Element): Text[] {
  const nodes: Text[] = [];
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) nodes.push(node as Text);
  return nodes;
}

const SENTENCES = [
  ["Korean", "27.0 설치됨 (", ") 확인"],
  ["Latin", "27.0 installed (", ") ok"],
] as const;

// An assistant message as ChatMarkdown draws it: the bundle path in inline code becomes an inert chip with the app's icon.
const markdownChip = (before: string, after: string) => (
  <ChatMarkdown
    text={`${before} \`/Applications/VSCodium.app\` ${after}`}
    cwd="/Users/me/repo"
    environmentId={GOAT2_ENVIRONMENT_ID}
  />
);
// The chip a desktop with shell actions draws for the same path: a button that opens the app, inside ChatMarkdown's root.
const buttonChip = (before: string, after: string) => (
  <div className="chat-markdown w-full min-w-0 text-sm leading-relaxed">
    <p>
      {before}{" "}
      <MarkdownFileLink
        label="VSCodium.app"
        appIconPath="/Applications/VSCodium.app"
        onOpen={() => undefined}
        copyMarkdown="[VSCodium.app](/Applications/VSCodium.app)"
      />{" "}
      {after}
    </p>
  </div>
);

for (const [kind, render] of [
  ["inert", markdownChip],
  ["button", buttonChip],
] as const) {
  for (const [name, before, after] of SENTENCES) {
    for (const width of [720, 220]) {
      it(`keeps the ${kind} app chip on the text baseline and line height (${name}, ${width}px)`, async () => {
        const box = await mount(render(before, after), width);
        const label = textNodes(box).find((node) => node.data.includes("VSCodium.app"))!;
        const chip = label.parentElement!.closest<HTMLElement>("[data-markdown-copy]")!;
        const paragraph = chip.closest("p")!;
        const chipLabel = glyphAt(label, label.data.indexOf("V"));
        // Every ASCII character of the sentence on the chip's line shares the label's baseline.
        const neighbours = textNodes(paragraph)
          .filter((node) => !chip.contains(node))
          .flatMap((node) =>
            Array.from(node.data, (ch, offset) => (/[()0-9a-z.]/.test(ch) ? [glyphAt(node, offset)] : [])).flat(),
          )
          .filter((glyph) => glyph.top < chipLabel.bottom && glyph.bottom > chipLabel.top);
        expect(neighbours.length).toBeGreaterThan(0);
        for (const glyph of neighbours) {
          expect(Math.abs(glyph.baseline - chipLabel.baseline)).toBeLessThanOrEqual(1);
        }
        // The chip adds no line height: the paragraph is a whole number of plain text lines, the chip within one.
        const plain = document.createElement("p");
        plain.textContent = "27.0 VSCodium.app";
        paragraph.after(plain);
        const lineHeight = plain.getBoundingClientRect().height;
        plain.remove();
        const height = paragraph.getBoundingClientRect().height;
        expect(Math.abs(height - Math.round(height / lineHeight) * lineHeight)).toBeLessThanOrEqual(1);
        expect(chip.getBoundingClientRect().height).toBeLessThanOrEqual(lineHeight + 0.5);
      });
    }
  }
}

// GOAT 1 draws a file or app link in prose as a link, not a pill (v1 apps/web/src/components/chat/MarkdownFileLink.tsx:345-393:
// ContextChip kind "mention", whose "link" appearance in components/ContextChip.tsx is the info color in the text's own
// font, no background, and a dashed underline on hover). Code spans stay code.
for (const [kind, render] of [
  ["inert", markdownChip],
  ["button", buttonChip],
] as const) {
  it(`draws the ${kind} app chip as GOAT 1's file link, in the link color with a hover underline`, async () => {
    const box = await mount(
      <>
        {render("27.0 installed (", ") ok")}
        <ChatMarkdown text="Run `npm test` first." cwd="/Users/me/repo" environmentId={GOAT2_ENVIRONMENT_ID} />
      </>,
      720,
    );
    const label = textNodes(box).find((node) => node.data.includes("VSCodium.app"))!;
    const chip = label.parentElement!.closest<HTMLElement>("[data-markdown-copy]")!;
    const sentence = chip.closest("p")!;
    const linkColor = document.createElement("span");
    linkColor.style.color = "var(--info-foreground)";
    sentence.append(linkColor);
    const style = getComputedStyle(chip);
    expect(style.color).toBe(getComputedStyle(linkColor).color);
    expect(getComputedStyle(label.parentElement!).color).toBe(getComputedStyle(linkColor).color);
    linkColor.remove();
    expect(style.fontFamily).toBe(getComputedStyle(sentence).fontFamily);
    expect(style.backgroundColor).toBe("rgba(0, 0, 0, 0)");
    expect(chip.querySelector("code")).toBeNull();
    expect(chip.closest("code")).toBeNull();
    expect(chip.querySelector("img[data-native-app-logo]")).not.toBeNull();
    if (kind === "button") {
      await parkPointer();
      await expect.poll(() => getComputedStyle(chip).textDecorationLine).toBe("none");
      await userEvent.hover(chip);
      await expect.poll(() => getComputedStyle(chip).textDecorationLine).toBe("underline");
      expect(getComputedStyle(chip).textDecorationStyle).toBe("dashed");
      await parkPointer();
      await expect.poll(() => getComputedStyle(chip).textDecorationLine).toBe("none");
    }
    // The inline code span next to it keeps the code look.
    const code = Array.from(box.querySelectorAll("code")).find((node) => node.textContent === "npm test")!;
    expect(getComputedStyle(code).fontFamily).toMatch(/mono/i);
  });
}
