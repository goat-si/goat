import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

// The avatar circle as the native header chip draws it (28 px) and as Home draws it (48/64 px).
vi.mock("react-native", () => ({
  View: ({ children, style }: { children?: ReactNode; style?: unknown }) => (
    <div data-style={JSON.stringify(style ?? null)}>{children}</div>
  ),
  Text: ({
    children,
    style,
    numberOfLines,
    adjustsFontSizeToFit,
  }: {
    children?: ReactNode;
    style?: { fontSize?: number };
    numberOfLines?: number;
    adjustsFontSizeToFit?: boolean;
  }) => (
    <span
      data-picture
      data-font-size={style?.fontSize}
      data-lines={numberOfLines}
      data-fit={adjustsFontSizeToFit ? "yes" : undefined}
    >
      {children}
    </span>
  ),
  Pressable: ({ children }: { children?: ReactNode }) => <button>{children}</button>,
  Image: ({ source, style }: { source?: { uri?: string }; style?: unknown }) => (
    <img data-avatar-img src={source?.uri} data-style={JSON.stringify(style ?? null)} alt="" />
  ),
  StyleSheet: { absoluteFill: {} },
  Easing: { linear: (value: number) => value },
  useAnimatedValue: () => ({ setValue: () => {}, interpolate: () => 0 }),
  Animated: { View: ({ children }: { children?: ReactNode }) => <div>{children}</div> },
}));
vi.mock("react-native-reanimated", () => {
  const chain = { duration: () => chain, reduceMotion: () => chain };
  return {
    default: { View: ({ children }: { children?: ReactNode }) => <div>{children}</div> },
    FadeIn: chain,
    ReduceMotion: { System: "system" },
  };
});
vi.mock("react-native-svg", () => ({
  default: ({ children }: { children?: ReactNode }) => <svg data-face>{children}</svg>,
  Path: ({ d }: { d?: string }) => <path d={d} />,
  Rect: () => null,
}));
vi.mock("uniwind", () => ({
  withUniwind: (component: unknown) => component,
  useResolveClassNames: () => ({ backgroundColor: "#f3f3f3" }),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
vi.mock("./useMobileGoatBotFace", () => ({
  useMobileGoatBotFace: () => ({ state: "idle", since: null }),
  useMobileGoatBotFaceMotion: () => null,
}));

import { GoatBotFaceAvatar } from "./GoatBotFace";
import { SHAPES } from "@goat2/bot-face/shapes";
import { mobileGoatBotMemberPicture } from "./mobileGoatBotMembers";

it("draws the bean preset as its own SVG shape", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<GoatBotFaceAvatar state="idle" size={40} emoji="bean" />));
  expect([...container.querySelectorAll("path")].some((path) => path.getAttribute("d") === SHAPES.bean.body)).toBe(true);
  expect(container.querySelector("[data-picture]")).toBeNull();
  await act(async () => root.unmount());
});

async function avatar(emoji: string | null, size: number) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<GoatBotFaceAvatar state="idle" size={size} emoji={emoji} />));
  const picture = container.querySelector<HTMLElement>("[data-picture]");
  const result = {
    text: picture?.textContent ?? null,
    fontSize: Number(picture?.dataset.fontSize ?? Number.NaN),
    lines: picture?.dataset.lines,
    fit: picture?.dataset.fit,
    face: container.querySelector("[data-face]") !== null,
  };
  await act(async () => root.unmount());
  return result;
}

it("draws the main bot's face, not the word goat, when GOAT 2 hands its face shape over as the avatar", async () => {
  // The host makes the main bot with face.shape "goat"; the header chip showed "goa" cut off.
  for (const size of [24, 28, 48, 64]) {
    const shown = await avatar("goat", size);
    expect(shown.text, String(size)).toBeNull();
    expect(shown.face, String(size)).toBe(true);
  }
});

it("gives a member whose avatar is a face shape name its initial", () => {
  expect(mobileGoatBotMemberPicture({ avatar: "circle", name: "scout" })).toBe("S");
  expect(mobileGoatBotMemberPicture({ avatar: "🦊", name: "scout" })).toBe("🦊");
});

it("keeps a lowercase word a person chose as the avatar, shrunk to fit", async () => {
  // Only face shape names stand for the drawn face; GOAT 1 kept any avatar text, and so does this.
  expect(mobileGoatBotMemberPicture({ avatar: "scout", name: "Scout" })).toBe("scout");
  const shown = await avatar("ok", 28);
  expect(shown.text).toBe("ok");
  expect(shown.face).toBe(false);
  expect(shown.fontSize * 2).toBeLessThanOrEqual(28 * 0.72);
});

it("keeps one emoji at half the circle and shrinks a longer picture to fit inside it", async () => {
  for (const size of [28, 48, 64]) {
    const one = await avatar("🐐", size);
    expect(one.text).toBe("🐐");
    expect(one.fontSize).toBe(size * 0.5);
    const two = await avatar("AB", size);
    expect(two.text).toBe("AB");
    // Two glyphs, each at most a font size wide, stay inside the circle's inner width.
    expect(two.fontSize * 2).toBeLessThanOrEqual(size * 0.72);
    expect(two.lines).toBe("1");
    expect(two.fit).toBe("yes");
  }
});

it("draws the new cat preset and renders custom avatar images with crop framing", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(<GoatBotFaceAvatar state="working" size={48} emoji="cat" />));
  expect([...container.querySelectorAll("path")].some((path) => path.getAttribute("d") === SHAPES.cat.body)).toBe(true);
  await act(async () =>
    root.render(
      <GoatBotFaceAvatar
        state="idle"
        size={48}
        emoji="cat"
        imageUri="file:///cache/av_test.png"
        imageCrop="rounded"
      />,
    ),
  );
  const img = container.querySelector<HTMLImageElement>("[data-avatar-img]");
  expect(img?.getAttribute("src")).toBe("file:///cache/av_test.png");
  expect(img?.dataset.style).toContain('"borderRadius":11');
  await act(async () => root.unmount());
});
