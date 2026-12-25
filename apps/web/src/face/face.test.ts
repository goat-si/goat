// One face engine for every bot (owner FACE FINAL, PRD goat2-design b794ff3): a member's eyes are v1's eye drawing, and
// the face state comes from the activity alone, never from the shape.
import { describe, expect, it } from "vitest";
import { goatBotFace } from "@goat2/client/runtime/goatBot/face";
import { goatBotSplitEyeArt, type GoatBotFaceState } from "@goat2/client/bot-face-head";
import { COLORS, resolveBotColor, SHAPES } from "@goat2/bot-face";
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
      for (const state of STATES) {
        const eyes = memberEyes(memberShapeId(shape), state);
        expect(eyes.left, shape).toBeLessThan(eyes.right);
        expect(eyes.left - 0.9, shape).toBeGreaterThan(2.5);
        expect(eyes.right + 0.9, shape).toBeLessThan(21.5);
        expect(eyes.y > 2 && eyes.y < 22, shape).toBe(true);
      }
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
  describe("a run that ended", () => {
    const at = Date.parse("2026-12-23T10:00:00.000Z");
    const ended = (id: string, status: string, outcome: string | null, answer = "Half an answer", endedAt = at) => {
      const time = new Date(endedAt).toISOString();
      return {
        ...card(), id, status, latestRunOutcome: outcome, latestAnswerExcerpt: answer, activeRunId: null, needsYou: null,
        updatedAt: time, latestRunCompletedAt: time,
      } as Goat2SidebarCard;
    };
    const own = (last: Goat2SidebarCard) => goatBotFace(botFaceInput(last, [], 0, false), at + 1_000).state;
    const worker = (...workers: Goat2SidebarCard[]) => goatBotFace(botFaceInput(null, workers, 0, false), at + 1_000).state;
    it.each([
      ["completed", "idle", "completed", "finished"],
      ["failed", "failed", "failed", "failed"],
      ["stopped by the person", "idle", "stopped_by_person", "idle"],
      ["no outcome", "idle", null, "idle"],
    ])("%s: the bot's own thread and a worker show the same face", (_, status, outcome, face) => {
      expect(own(ended("a", status, outcome))).toBe(face);
      expect(worker(ended("w", status, outcome))).toBe(face);
    });
    it("keeps a stopped worker as the newest end, also when it wrote nothing, so an older success is not celebrated", () => {
      const before = ended("before", "idle", "completed", "Done", at - 1_000);
      for (const answer of ["Half an answer", ""]) {
        const workers = [before, ended("w", "idle", "stopped_by_person", answer)];
        expect(botFaceInput(null, workers, 0, false).tasks?.ended).toEqual({ status: "cancelled", at });
        expect(worker(...workers)).toBe("idle");
      }
    });
  });
  it("resolves host-stored hex colors and palette names consistently", () => {
    expect(resolveBotColor("#D6A23F").hex).toBe("#D6A23F");
    expect(resolveBotColor("#e9782f").hex).toBe("#E9782F");
    expect(resolveBotColor("wheat").hex).toBe(COLORS.wheat.hex);
    expect(resolveBotColor("not-a-color").hex).toBe(COLORS.zinc.hex);
    expect(resolveBotColor("#D6A23F").paletteId).toBe("wheat");
    expect(resolveBotColor("#e9782f").paletteId).toBe("ember");
  });
});

