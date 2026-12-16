// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import {
  adoptAssistantAudioElement,
  cutAssistantOutputWithRamp,
  duckAssistantOutput,
  resetAllLiveVoiceMeters,
  restoreAssistantOutput,
  resumeAssistantOutput,
  setAssistantSpeakerMuted,
} from "./liveVoiceAudioMeter.ts";
import { createLivePlayout, LIVE_DUCK_GAIN, livePlayout } from "./liveVoicePlayback.ts";

const audio = () => ({ volume: 1 }) as HTMLAudioElement;

afterEach(() => {
  resetAllLiveVoiceMeters();
  livePlayout.reset({ clearSpeakerMute: true });
});

describe("assistant playout: normal, ducked, cut", () => {
  it("restores full volume on the next valid reply after a cut (the cut then restore bug)", () => {
    const el = audio();
    cutAssistantOutputWithRamp(el);
    expect(el.volume).toBe(0);
    // The old restore was a no-op after a cut, which is right for noise release and was wrong for the next reply.
    restoreAssistantOutput(el);
    expect(el.volume).toBe(0);
    expect(livePlayout.state).toBe("cut");
    expect(resumeAssistantOutput(el)).toBe(true);
    expect(el.volume).toBe(1);
    expect(livePlayout.state).toBe("normal");
  });

  it("dips while the person may be speaking and comes back when it was only noise", () => {
    const el = audio();
    duckAssistantOutput(el);
    expect(el.volume).toBeCloseTo(LIVE_DUCK_GAIN);
    restoreAssistantOutput(el);
    expect(el.volume).toBe(1);
    // A cut is never softened into a dip.
    cutAssistantOutputWithRamp(el);
    duckAssistantOutput(el);
    expect(el.volume).toBe(0);
  });

  it("refuses to resume the generation that was cut, and resumes the next one", () => {
    const el = audio();
    cutAssistantOutputWithRamp(el, "reply-a");
    expect(resumeAssistantOutput(el, "reply-a")).toBe(false);
    expect(el.volume).toBe(0);
    expect(resumeAssistantOutput(el, "reply-b")).toBe(true);
    expect(el.volume).toBe(1);
  });

  it("keeps the person's speaker mute through a cut, a new reply and a replaced output", () => {
    const first = audio();
    setAssistantSpeakerMuted(first, true);
    expect(first.volume).toBe(0);
    cutAssistantOutputWithRamp(first);
    resumeAssistantOutput(first);
    expect(first.volume).toBe(0);
    // A reconnect creates a new audio element: it starts muted, not at the element's default volume.
    const second = adoptAssistantAudioElement({ volume: 1 } as HTMLAudioElement, {} as MediaStream);
    expect(second.volume).toBe(0);
    setAssistantSpeakerMuted(second, false);
    expect(second.volume).toBe(1);
    // The replaced element is no longer driven.
    expect(first.volume).toBe(0);
  });

  it("drives every registered output and survives a broken one", () => {
    const playout = createLivePlayout();
    const gains: number[] = [];
    playout.addSink(() => {
      throw new Error("output gone");
    });
    const remove = playout.addSink((gain) => gains.push(gain));
    playout.duck();
    playout.cut("g1");
    playout.releaseDuck();
    playout.resume("g2");
    remove();
    playout.cut();
    expect(gains).toEqual([1, LIVE_DUCK_GAIN, 0, 1]);
  });
});
