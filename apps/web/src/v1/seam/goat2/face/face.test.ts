// One face engine for every bot (owner FACE FINAL, PRD goat2-design b794ff3): a member's eyes are v1's eye drawing, and
// the face state comes from the activity alone, never from the shape.
import { describe, expect, it } from "vitest";
import { goatBotFace, goatBotHeadArt, type GoatBotFaceState } from "@goat/client-runtime/goatBot";
import { COLORS, resolveFaceColorHex, resolveFaceColorKey, SHAPES } from "@goat2/bot-face";
import { demoWorld } from "../../../../host/demoWorld.ts";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";
import { faceArt, GOAT_BOT_EYES } from "./faceArt.ts";
import { botFaceInput } from "./faceShell.ts";
import { memberEyes, memberShapeId } from "./memberShapes.ts";

const STATES: GoatBotFaceState[] = ["idle", "reading", "working", "waiting", "failed", "finished", "sleeping"];
const card = () => Object.values(demoWorld().threads)[0]!.card as unknown as Goat2SidebarCard;

describe("bot face engine (v1 goatBot)", () => {
  it("draws v1's GOAT Bot eyes exactly at GOAT Bot's eye centres, for every state", () => {
    for (const state of STATES) expect(faceArt(state, GOAT_BOT_EYES), state).toEqual(goatBotHeadArt(state));
  });
  it("places every member shape's eyes inside the 20-unit face box, left of right, on one line", () => {
    for (const shape of Object.keys(SHAPES)) {
      const eyes = memberEyes(memberShapeId(shape));
      expect(eyes.left, shape).toBeLessThan(eyes.right);
      for (const x of [eyes.left, eyes.right]) expect(x > 2 && x < 22, shape).toBe(true);
      expect(eyes.y > 2 && eyes.y < 22, shape).toBe(true);
    }
  });
  it("reads a bot's state from its activity: running works, an open ask waits, the person's message is read", () => {
    const now = Date.now();
    const at = new Date(now).toISOString();
    const running = { ...card(), status: "running", updatedAt: at } as Goat2SidebarCard;
    expect(goatBotFace(botFaceInput(running, [], 0, false), now).state).toBe("working");
    expect(goatBotFace(botFaceInput(running, [], 1, false), now).state).toBe("waiting");
    expect(goatBotFace(botFaceInput(null, [], 0, true), now).state).toBe("reading");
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


it("seats both eyes on each custom profile and projects a closed silhouette through a full turn", async () => {
  const { roundedPortrait, portraitCamera, projectEye } = await import("./portraitProjection");
  for (const id of Object.keys(SHAPES) as Array<keyof typeof SHAPES>) {
    const mesh = roundedPortrait(SHAPES[id].body, .88);
    for (const eye of SHAPES[id].eyes) {
      const x = Number(eye.x) + 1.6 - mesh.cx, y = Number(eye.y) + 3.3 - mesh.cy;
      const seat = mesh.eyeSeat(x,y);
      expect(seat.centre[2]).toBeGreaterThan(0);
      expect(projectEye(portraitCamera(0,0),seat)).toMatchObject({x,y,a:1,d:1});
      expect(projectEye(portraitCamera(Math.PI,0),seat).opacity).toBe(0);
    }
    for(const angle of [0.55, Math.PI/2, Math.PI, 1.5*Math.PI]){
      const outline = mesh.outline(portraitCamera(.4,-.2,{a:.35,phi:angle}),[0,0,0]);
      expect(outline).toMatch(/^M.*Z$/);
      expect(outline).not.toMatch(/NaN|Infinity/);
    }
  }
});
