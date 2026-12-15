import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({ useWindowDimensions: () => ({ width: 390, fontScale: 1 }) }));
vi.mock("react-native-svg", () => ({ default: () => null, Path: () => null }));
vi.mock("uniwind", () => ({ useResolveClassNames: () => ({}), withUniwind: <T,>(component: T) => component }));

const { mobileBotRosterAvatar } = await import("./MobileBotRosterNativeView");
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
