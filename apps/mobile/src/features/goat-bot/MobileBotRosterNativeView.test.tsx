// @vitest-environment jsdom
// @effect-diagnostics nodeBuiltinImport:off - intercept the Expo view's lazy CommonJS require.
import { createRequire, Module } from "node:module";
import { EnvironmentId } from "@goat2/contracts";
import { act, useLayoutEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import type { RosterModel } from "../../../modules/goat-bot-roster";
import * as picture from "./goatBotAvatarPicture";
import type { MobileBotRosterNativeProps, MobileBotRosterNativeRow } from "./MobileBotRosterNativeView";

const display = { width: 390, fontScale: 1, color: "#FFFFFF" };
vi.mock("react-native", () => ({ useWindowDimensions: () => display }));
vi.mock("react-native-svg", () => ({ default: () => null, Path: () => null }));
vi.mock("uniwind", () => ({
  useResolveClassNames: () => ({ color: display.color, backgroundColor: display.color, borderColor: display.color }),
  withUniwind: <T,>(component: T) => component,
}));
const resolutions: Array<(uri: string | null) => void> = [];
vi.mock("./useMobileBotAvatarUri", () => ({
  useMobileBotAvatarUri() {
    const [uri, resolve] = useState<string | null>(null);
    useLayoutEffect(() => { resolutions.push(resolve); }, []);
    return uri;
  },
}));

const { MobileBotRosterNative, mobileBotRosterAvatar } = await import("./MobileBotRosterNativeView");
const { GOAT_BOT_HEAD_PATH } = await import("@goat2/client-runtime/goatBot");
const { SHAPES, COLORS } = await import("@goat2/bot-face/shapes");

const theme = {
  roster: {
    screen: "#FFFFFF", groupedCard: "#F3F3F3", foreground: "#0D0D0D", foregroundMuted: "#5D5D5D", border: "#ECECEC",
    rowHover: "#F3F3F3", attention: "#B45309", statusOnline: "#059669", icon: "#0D0D0D", iconMuted: "#5D5D5D",
  },
  ink: "#0D0D0D",
  eyes: "#FFFFFF",
  rings: { active: "#0D0D0D", failed: "#C10007", finished: "#00A36C" },
};

const member = (overrides: Record<string, unknown> = {}) => ({
  role: "member" as const,
  name: "Atlas",
  avatar: null,
  color: "#3366FF",
  avatarImageUrl: null,
  avatarCrop: null,
  ...overrides,
});

describe("mobileBotRosterAvatar", () => {
  it("draws the main bot's GOAT head at 0.86 of its circle, as GoatBotFaceAvatar does", () => {
    const avatar = mobileBotRosterAvatar({ profile: null, state: "idle", size: 66, photoUri: null, theme });
    expect(avatar.frame).toEqual({ radius: 33, fill: "#F3F3F3", inset: null, ring: null });
    expect(avatar.content.kind).toBe("art");
    if (avatar.content.kind !== "art") return;
    expect(avatar.content.art.scale).toBe(0.86);
    expect(avatar.content.art.viewBox).toEqual([2, 2, 20, 20]);
    expect(avatar.content.art.paths[0]).toEqual({ d: GOAT_BOT_HEAD_PATH, fill: "#0D0D0D" });
    expect(avatar.photo).toBeNull();
  });

  it("keeps the face's own signals on the drawn head: working rings, waiting does not", () => {
    expect(mobileBotRosterAvatar({ profile: null, state: "working", size: 66, photoUri: null, theme }).frame.ring).toBe("#0D0D0D");
    expect(mobileBotRosterAvatar({ profile: null, state: "waiting", size: 66, photoUri: null, theme }).frame.ring).toBeNull();
    const sleeping = mobileBotRosterAvatar({ profile: null, state: "sleeping", size: 66, photoUri: null, theme });
    expect(sleeping.content.kind === "art" && sleeping.content.art.paths.some((path) => path.stroke === "#0D0D0D")).toBe(true);
  });

  it("draws a member's initial on its colour with the readable text colour", () => {
    const avatar = mobileBotRosterAvatar({ profile: member(), state: "idle", size: 66, photoUri: null, theme });
    expect(avatar.frame).toEqual({ radius: 33, fill: "#3366FF", inset: null, ring: null });
    expect(avatar.content).toEqual({ kind: "picture", text: "A", fontSize: 33, color: "#FFFFFF", opacity: 1 });
  });

  it("parts a ring from a member's colour with the surface hairline", () => {
    const avatar = mobileBotRosterAvatar({ profile: member(), state: "reading", size: 34, photoUri: null, theme });
    expect(avatar.frame).toEqual({ radius: 17, fill: "#FFFFFF", inset: "#3366FF", ring: "#0D0D0D" });
  });

  it("mixes a sleeping member's colour toward the card surface", () => {
    const avatar = mobileBotRosterAvatar({ profile: member(), state: "sleeping", size: 34, photoUri: null, theme });
    expect(avatar.frame.fill).not.toBe("#3366FF");
    expect(avatar.frame.fill).toMatch(/^#[0-9A-F]{6}$/u);
  });

  it("dims an uncoloured picture while it sleeps", () => {
    const avatar = mobileBotRosterAvatar({
      profile: member({ color: undefined, avatar: "🐙" }), state: "sleeping", size: 34, photoUri: null, theme,
    });
    expect(avatar.content).toMatchObject({ kind: "picture", text: "🐙", color: "#0D0D0D", opacity: 0.5 });
  });

  it("draws a preset face on its colour with the screen-coloured eyes", () => {
    const avatar = mobileBotRosterAvatar({ profile: member({ avatar: "bean" }), state: "idle", size: 34, photoUri: null, theme });
    expect(avatar.content.kind).toBe("art");
    if (avatar.content.kind !== "art") return;
    expect(avatar.content.art.viewBox).toEqual([0, 0, 40, 40]);
    expect(avatar.content.art.scale).toBe(1);
    expect(avatar.content.art.paths[0]).toEqual({ d: SHAPES.bean.body, fill: "#3366FF" });
    expect(avatar.content.art.paths.slice(1).every((path) => path.fill === "#FFFFFF" || path.stroke === "#FFFFFF")).toBe(true);
    const uncoloured = mobileBotRosterAvatar({
      profile: member({ avatar: "bean", color: undefined }), state: "sleeping", size: 34, photoUri: null, theme,
    });
    if (uncoloured.content.kind !== "art") throw new Error("preset");
    expect(uncoloured.content.art.paths[0]?.fill).toBe(COLORS.zinc.hex);
    expect(uncoloured.content.art.paths.find((path) => path.transform)?.transform).toEqual([2, 0, 0, 2, -4, 0]);
  });

  it("gives a photo its crop and keeps the face as its fallback", () => {
    const avatar = mobileBotRosterAvatar({
      profile: member({ avatarCrop: "square" }), state: "working", size: 66, photoUri: "file:///cache/a.png", theme,
    });
    expect(avatar.photo).toEqual({
      uri: "file:///cache/a.png",
      frame: { radius: 5, fill: "#F3F3F3", inset: null, ring: "#0D0D0D" },
    });
    expect(avatar.frame.radius).toBe(33);
    expect(avatar.content).toMatchObject({ kind: "picture", text: "A" });
  });
});

interface NativeProps {
  modelJson: string;
  style: { height: number };
  onRosterAction: (event: { nativeEvent: { epoch: string; kind: "open"; botId: string } }) => void;
  onFirstPopulatedDisplay: (event: { nativeEvent: { rows: number } }) => void;
  onUnsupported: (event: { nativeEvent: { reason: string } }) => void;
}

const commits: NativeProps[] = [];
function Native(props: NativeProps) {
  useLayoutEffect(() => { commits.push(props); });
  return null;
}

const path = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png";
const row = (changes?: Partial<MobileBotRosterNativeRow>): MobileBotRosterNativeRow => ({
  id: "atlas", name: "Atlas", section: "list", subtitle: "Ready", label: "Open Atlas",
  showSubtitle: false, status: "plain", needsYouDot: false, faceState: "idle",
  profile: member(), pin: { label: "Pin Atlas", enabled: true }, unpin: null, ...changes,
});
const photo = () => row({ profile: member({ avatarImageUrl: path, sessionThreadId: "thread" }) });
const last = () => commits.at(-1)!;
const model = (props = last()): RosterModel => JSON.parse(props.modelJson);
const uri = (props = last()) => model(props).rows[0]?.avatar.photo?.uri ?? null;

const nativeRequire = createRequire(import.meta.url);
const expoPath = nativeRequire.resolve("expo");
const originalExpo = nativeRequire.cache[expoPath];

function mount() {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const expo = new Module(expoPath);
  expo.exports = { requireNativeView: () => Native };
  expo.loaded = true;
  nativeRequire.cache[expoPath] = expo;
  const container = document.createElement("div");
  const root = createRoot(container);
  const rosterSession = {};
  const render = async (changes: Partial<MobileBotRosterNativeProps> = {}) => {
    act(() => root.render(
      <MobileBotRosterNative
        rosterSession={rosterSession} environmentId={EnvironmentId.make("home")} epoch="1"
        populated source="live" listHeader="Bots" more={{ label: "More" }} rows={[row()]}
        fallback="Fallback" onAction={vi.fn()} {...changes}
      />,
    ));
    await act(async () => { await vi.dynamicImportSettled(); });
  };
  return { render, container, unmount: () => act(() => root.unmount()) };
}

afterEach(() => {
  if (originalExpo) nativeRequire.cache[expoPath] = originalExpo;
  else delete nativeRequire.cache[expoPath];
  resolutions.length = commits.length = 0;
  display.fontScale = 1;
  display.color = "#FFFFFF";
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("MobileBotRosterNative", () => {
  it("reuses prepared avatars and serialized models across fresh equivalent rows and keeps callbacks fresh", async () => {
    const app = mount();
    try {
      const stringify = vi.spyOn(JSON, "stringify");
      const prepare = vi.spyOn(picture, "goatBotPictureFontSize");
      const models = () => stringify.mock.calls.filter(([value]) => value?.pinIcon);
      const onAction = vi.fn();
      const onFirstPopulatedDisplay = vi.fn();
      await app.render();
      expect(models()).toHaveLength(1);
      await app.render();
      await app.render({ onAction, onFirstPopulatedDisplay, fallback: "Updated fallback" });
      const nativeEvent = { epoch: "1", kind: "open" as const, botId: "atlas" };
      last().onRosterAction({ nativeEvent });
      expect(onAction).toHaveBeenCalledWith(nativeEvent);
      last().onFirstPopulatedDisplay({ nativeEvent: { rows: 1 } });
      expect(onFirstPopulatedDisplay).toHaveBeenCalledWith({ rows: 1 });
      expect(models()).toHaveLength(1);
      expect(prepare).toHaveBeenCalledTimes(1);
      await app.render({ rows: [row({ subtitle: "Working" })], fallback: "Updated fallback" });
      expect(model().rows[0]?.subtitle).toBe("Working");
      expect(models()).toHaveLength(2);
      vi.spyOn(console, "warn").mockImplementation(() => {});
      act(() => last().onUnsupported({ nativeEvent: { reason: "unsupported" } }));
      expect(app.container.textContent).toBe("Updated fallback");
    } finally { app.unmount(); }
  });

  it("updates labels, pin actions, face, theme, scale and epoch", async () => {
    const app = mount();
    try {
      await app.render();
      await app.render({ rows: [row({ label: "Open bot" })] });
      expect(model().rows[0]?.label).toBe("Open bot");
      await app.render();
      await app.render({ rows: [row({ pin: { label: "Pin Atlas", enabled: false } })] });
      expect(model().rows[0]?.pin?.enabled).toBe(false);
      await app.render();
      await app.render({ rows: [row({ profile: member({ avatar: "🐙" }) })] });
      expect(model().rows[0]?.avatar.content).toMatchObject({ text: "🐙" });
      await app.render();
      display.color = "#121212";
      await app.render();
      expect(model().theme.screen).toBe(display.color);
      display.fontScale = 1.5;
      await app.render();
      expect(model().fontScale).toBe(1.5);
      await app.render({ epoch: "2" });
      expect(model().epoch).toBe("2");
      await app.render({ epoch: "2", source: "kept", populated: false, more: null });
      expect(model()).toMatchObject({ source: "kept", populated: false, more: null });
    } finally { app.unmount(); }
  });

  it("uses a positive split width for height only", async () => {
    const app = mount();
    try {
      const rows = ["a", "b", "c"].map(id => row({ id, section: "pinned" }));
      await app.render({ rows });
      const full = last().style.height;
      await app.render({ rows, rosterWidth: 200 });
      expect(last().style.height).toBeGreaterThan(full);
      await app.render({ rows, rosterWidth: 0 });
      expect(last().style.height).toBe(full);
    } finally { app.unmount(); }
  });

  it.each(["pending", "settled"])("never commits a %s prior session photo at the same path", async (status) => {
    const app = mount();
    try {
      await app.render({ rows: [photo()] });
      const resolveA = resolutions[0]!;
      if (status === "settled") {
        act(() => resolveA("file:///a"));
        expect(uri()).toBe("file:///a");
      }
      commits.length = 0;
      await app.render({ rows: [photo()], rosterSession: { privateMarker: "session-B" } });
      act(() => resolveA("file:///late-a"));
      expect(commits.length).toBeGreaterThan(0);
      expect(commits.every(commit => uri(commit) === null && !commit.modelJson.includes("session-B"))).toBe(true);
      expect(resolutions).toHaveLength(2);
      act(() => resolutions[1]!("file:///b"));
      expect(uri()).toBe("file:///b");
      act(() => resolutions[1]!(null));
      expect(uri()).toBeNull();
    } finally { app.unmount(); }
  });

  it.each(["removal", "lost authority"])("rechecks a returning photo after %s", async (reason) => {
    const app = mount();
    try {
      const rows = [photo(), { ...photo(), id: "other" }];
      await app.render({ rows });
      act(() => resolutions[0]!("file:///old"));
      expect(uri()).toBe("file:///old");
      await app.render({ rows: [photo()] });
      expect(uri()).toBe("file:///old");
      expect(resolutions).toHaveLength(1);
      await app.render(reason === "removal" ? {} : { rows, environmentId: null });
      expect(uri()).toBeNull();
      commits.length = 0;
      await app.render({ rows: [photo()] });
      expect(commits.map(commit => uri(commit))).toEqual([null]);
      act(() => resolutions[1]!("file:///fresh"));
      expect(uri()).toBe("file:///fresh");
    } finally { app.unmount(); }
  });
});
