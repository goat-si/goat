// One face engine for every bot (owner FACE FINAL, PRD goat2-design b794ff3): a member's eyes are v1's eye drawing, and
// the face state comes from the activity alone, never from the shape.
import { describe, expect, it } from "vitest";
import { goatBotFace } from "@goat2/client/runtime/goatBot/face";
import { goatBotSplitEyeArt, type GoatBotFaceState } from "@goat2/client/bot-face-head";
import { COLORS, resolveFaceColorHex, resolveFaceColorKey, SHAPES } from "@goat2/bot-face";
import { demoWorld } from "../host/demoWorld.ts";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";
import { faceSplitEyeArt } from "./faceArt.ts";
import { botFaceInput } from "./faceShell.ts";
import { memberEyes, memberShapeId } from "./memberShapes.ts";

const STATES: Exclude<GoatBotFaceState, "sleeping">[] = ["idle", "reading", "working", "connecting", "waiting", "failed", "finished"];
const card = () => Object.values(demoWorld().threads)[0]!.card as unknown as Goat2SidebarCard;

describe("bot face engine (v1 goatBot)", () => {
  it("gives a member GOAT's own eyes, for every waking state", () => {
    for (const state of STATES) expect(faceSplitEyeArt(state, { left: 8.9, right: 15.1, y: 12.4 }), state).toEqual(goatBotSplitEyeArt(state));
  });
  it("places every member shape's eyes inside the 20-unit face box, left of right", () => {
    for (const shape of Object.keys(SHAPES)) {
      const eyes = memberEyes(memberShapeId(shape));
      expect(eyes.left, shape).toBeLessThan(eyes.right);
      expect(eyes.left - 0.9, shape).toBeGreaterThan(2.5);
      expect(eyes.right + 0.9, shape).toBeLessThan(21.5);
      expect(eyes.y > 2 && eyes.y < 22, shape).toBe(true);
    }
  });
  it("reads a bot's state from its activity: running works, connecting handshakes, an open ask waits, the person's message is read", () => {
    const now = Date.now();
    const at = new Date(now).toISOString();
    const running = { ...card(), status: "running", updatedAt: at } as Goat2SidebarCard;
    expect(goatBotFace(botFaceInput(running, [], 0, false), now).state).toBe("working");
    expect(goatBotFace(botFaceInput(running, [], 1, false), now).state).toBe("waiting");
    expect(goatBotFace(botFaceInput(null, [], 0, true), now).state).toBe("reading");
    expect(goatBotFace(botFaceInput(null, [], 0, false, true), now).state).toBe("connecting");
    const worker = { ...card(), id: "w", status: "running", updatedAt: at } as Goat2SidebarCard;
    expect(goatBotFace(botFaceInput(null, [worker], 0, false), now).state).toBe("working");
  });
  it("resolves host-stored hex colors and palette names consistently", () => {
    expect(resolveFaceColorHex("#D6A23F")).toBe("#D6A23F");
    expect(resolveFaceColorHex("#e9782f")).toBe("#E9782F");
    expect(resolveFaceColorHex("wheat")).toBe(COLORS.wheat.hex);
    expect(resolveFaceColorHex("not-a-color")).toBe(COLORS.zinc.hex);
    expect(resolveFaceColorKey("#D6A23F")).toBe("wheat");
    expect(resolveFaceColorKey("#e9782f")).toBe("ember");
  });
});

