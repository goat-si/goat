// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { createLiveTimeline, reduceLiveTimeline, type LiveTimeline } from "@goat2/client/live-transcript";
import {
  adoptAssistantAudioElement,
  attachOutputAnalyser,
  peekLiveVoiceAudioLevels,
  pushPcmSamplesLevel,
  sampleLiveVoiceAudioLevels,
  updateLiveVoiceAudioLevels,
  cutAssistantOutputWithRamp,
  duckAssistantOutput,
  resetAllLiveVoiceMeters,
  restoreAssistantOutput,
  resumeAssistantOutput,
  setAssistantSpeakerMuted,
} from "./liveVoiceAudioMeter.ts";
import { createLivePlayout, LIVE_DUCK_GAIN, livePlayout } from "./liveVoicePlayback.ts";
import { applyLiveV2Effect, LiveV2Channel, type LiveV2Effect } from "./liveVoiceV2.ts";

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

// ---------------------------------------------------------------------------
// From a v2 frame to the playout: what is audible follows turns and generations, never captions.
// ---------------------------------------------------------------------------

const frame = (seq: number, payload: object) => JSON.stringify({ v: 2, sessionId: "s1", epoch: "e1", seq, scopeRevision: 1, payload });
const caption = (rev: number, op: string, text: string | undefined, extra: object = {}) => ({
  kind: "caption",
  turnId: "t1",
  role: "assistant",
  segmentId: "seg1",
  utteranceId: "u1",
  outputGeneration: "g1",
  rev,
  op,
  ...(text === undefined ? {} : { text }),
  ...extra,
});
function channelWith(effects: LiveV2Effect[]) {
  let timeline: LiveTimeline = createLiveTimeline({ sessionId: "s1", epoch: "e1", scopeRevision: 1 });
  const ch = new LiveV2Channel(
    { sessionId: "s1", epoch: "e1", scopeRevision: 1 },
    { send: () => true, dispatch: (event) => (timeline = reduceLiveTimeline(timeline, event)), getTimeline: () => timeline, now: () => 0, onEffect: (effect) => effects.push(effect) },
  );
  return { ch };
}

describe("an interrupt whose caption never named a generation", () => {
  const phase = (seq: number, turnId: string, output: string, generation?: string) =>
    frame(seq, { kind: "phase", turnId, input: "listening", output, ...(generation ? { outputGeneration: generation } : {}) });
  const bare = (rev: number, op: string, text: string | undefined, extra: object = {}) => caption(rev, op, text, { outputGeneration: undefined, ...extra });
  function playout() {
    livePlayout.reset({ clearSpeakerMute: true });
    const effects: LiveV2Effect[] = [];
    const { ch } = channelWith(effects);
    const audio = { volume: 1 } as HTMLAudioElement;
    const generation = { current: "g0" };
    const deps = { patch: () => {}, audio: () => audio, pcm: () => null, channel: () => null, generation, onIdle: () => {}, onTerminal: () => {}, onScopeRefused: () => {} };
    const receive = (raw: string) => {
      const accepted = ch.receive(raw);
      for (const effect of effects.splice(0)) applyLiveV2Effect(effect, deps);
      return accepted;
    };
    return { receive, audio, generation };
  }
  afterEach(() => livePlayout.reset({ clearSpeakerMute: true }));

  it("does not silence a newer turn that plays before its first caption while the old segment is still open", () => {
    const p = playout();
    p.receive(frame(1, bare(1, "append", "first reply ")));
    p.receive(phase(2, "t1", "playing", "g1"));
    // The next turn's audio starts before any caption of it: seg1 is still the last open text.
    p.receive(phase(3, "t2", "playing", "g2"));
    expect(p.generation.current).toBe("g2");
    expect(p.receive(frame(4, bare(2, "interrupt", undefined)))).toBe(true);
    expect(p.audio.volume).toBe(1);
    expect(livePlayout.state).toBe("normal");
  });

  it("cuts the reply that is still playing when its text was already final", () => {
    const p = playout();
    p.receive(phase(1, "t1", "playing", "g1"));
    p.receive(frame(2, bare(1, "final", "A short answer.")));
    // The words are complete, the audio is not: the person interrupts it.
    expect(p.receive(frame(3, bare(2, "interrupt", undefined, { heardChars: 7 })))).toBe(true);
    expect(p.audio.volume).toBe(0);
    expect(livePlayout.state).toBe("cut");
  });

  it("follows the playing turn when the host names no generation anywhere", () => {
    const p = playout();
    p.receive(frame(1, bare(1, "append", "first reply ")));
    p.receive(phase(2, "t1", "playing"));
    p.receive(phase(3, "t2", "playing"));
    // An interrupt of the earlier turn's segment: another turn is the one playing.
    p.receive(frame(4, bare(2, "interrupt", undefined)));
    expect(p.audio.volume).toBe(1);
    // A final of the playing turn, then its interrupt: that is the audible output.
    p.receive(frame(5, bare(1, "final", "second reply.", { segmentId: "seg2", utteranceId: "u2", turnId: "t2" })));
    p.receive(frame(6, bare(2, "interrupt", undefined, { segmentId: "seg2", utteranceId: "u2", turnId: "t2" })));
    expect(p.audio.volume).toBe(0);
  });

  it("keeps a segment with the generation its turn had when it appeared, when the turn later gets another", () => {
    const p = playout();
    p.receive(phase(1, "t1", "playing", "g1"));
    p.receive(frame(2, bare(1, "final", "Part one.")));
    // The same turn continues with a new generation (a later part of the response).
    p.receive(phase(3, "t1", "playing", "g2"));
    p.receive(frame(4, bare(2, "interrupt", undefined)));
    expect(p.audio.volume).toBe(1);
    // A phase cut that names no generation takes the turn's newest one.
    p.receive(phase(5, "t1", "cut"));
    expect(p.audio.volume).toBe(0);
  });
});

it("takes the playing generation from a snapshot when the phase that announced it was lost", () => {
  livePlayout.reset({ clearSpeakerMute: true });
  const effects: LiveV2Effect[] = [];
  const { ch } = channelWith(effects);
  const audio = { volume: 1 } as HTMLAudioElement;
  const generation = { current: "g0" };
  const deps = { patch: () => {}, audio: () => audio, pcm: () => null, channel: () => null, generation, onIdle: () => {}, onTerminal: () => {}, onScopeRefused: () => {} };
  const receive = (raw: string) => {
    const accepted = ch.receive(raw);
    for (const effect of effects.splice(0)) applyLiveV2Effect(effect, deps);
    return accepted;
  };
  receive(frame(1, { kind: "phase", turnId: "t1", outputGeneration: "g1", input: "listening", output: "playing" }));
  receive(frame(2, { kind: "phase", turnId: "t1", outputGeneration: "g1", input: "speech", output: "cut" }));
  expect(audio.volume).toBe(0);
  // The frames that announced the next reply (g2) are lost; the host answers the resync with a snapshot and
  // sends g2's audio right after it.
  receive(frame(5, { kind: "phase", turnId: "t2", outputGeneration: "g2", input: "listening", output: "playing" }));
  expect(generation.current).toBe("g1");
  const snapshot = { kind: "snapshot", throughSeq: 5, activeSegments: [], recentFinals: [], jobs: [], notices: [], generations: [{ turnId: "t1", outputGeneration: "g1", cut: true }, { turnId: "t2", outputGeneration: "g2", cut: false }] };
  expect(receive(frame(6, snapshot))).toBe(true);
  // Audio that arrives now is g2's, and it is heard.
  expect(generation.current).toBe("g2");
  expect(audio.volume).toBe(1);
  expect(livePlayout.state).toBe("normal");
  livePlayout.reset({ clearSpeakerMute: true });
});

describe("meter timing", () => {
  const fakeAnalyser = (amplitude: () => number) =>
    ({
      fftSize: 512,
      frequencyBinCount: 256,
      context: { sampleRate: 48_000 },
      getFloatTimeDomainData: (buf: Float32Array) => buf.fill(amplitude()),
      getFloatFrequencyData: (buf: Float32Array) => buf.fill(-40),
      disconnect: () => undefined,
    }) as unknown as AnalyserNode;

  it("a second orb reading in the same frame does not speed up the motion", () => {
    attachOutputAnalyser(fakeAnalyser(() => 0.2));
    sampleLiveVoiceAudioLevels(false, 1_000);
    const one = sampleLiveVoiceAudioLevels(false, 1_016).outputLevel;
    resetAllLiveVoiceMeters();
    attachOutputAnalyser(fakeAnalyser(() => 0.2));
    sampleLiveVoiceAudioLevels(false, 1_000);
    sampleLiveVoiceAudioLevels(false, 1_016);
    const two = sampleLiveVoiceAudioLevels(false, 1_017).outputLevel;
    expect(two).toBe(one);
    // A render only peeks.
    expect(peekLiveVoiceAudioLevels().outputLevel).toBe(one);
  });

  it("meters a reply played through its own audio graph and stops when the player closes", () => {
    const stop = attachOutputAnalyser(fakeAnalyser(() => 0.2));
    let level = 0;
    for (let t = 0; t <= 400; t += 16) level = sampleLiveVoiceAudioLevels(false, 2_000 + t).outputLevel;
    expect(level).toBeGreaterThan(0.5);
    stop();
    expect(peekLiveVoiceAudioLevels().outputLevel).toBe(0);
  });

  it("latches the person's speech so a level near the threshold cannot flicker", () => {
    const chunk = (amplitude: number) => new Float32Array(1_600).fill(amplitude);
    let now = 5_000;
    const feed = (amplitude: number, ms: number) => {
      for (let t = 0; t < ms; t += 33) pushPcmSamplesLevel(chunk(amplitude), false, (now += 33));
    };
    feed(0, 500); // a quiet room
    feed(0.1, 300); // a clear word
    expect(peekLiveVoiceAudioLevels().inputSpeaking).toBe(true);
    feed(0.015, 800); // the voice drops between the release and the threshold
    const level = peekLiveVoiceAudioLevels().inputLevel;
    expect(level).toBeGreaterThan(0.05);
    expect(level).toBeLessThan(0.08);
    expect(peekLiveVoiceAudioLevels().inputSpeaking).toBe(true);
    // Silence: off only after the 250 ms hold.
    const silentFrom = now;
    let offAt: number | null = null;
    for (let t = 0; t < 1_500 && offAt === null; t += 33) {
      pushPcmSamplesLevel(chunk(0), false, (now += 33));
      if (!peekLiveVoiceAudioLevels().inputSpeaking) offAt = now;
    }
    expect(offAt).not.toBeNull();
    expect(offAt! - silentFrom).toBeGreaterThanOrEqual(250);
  });

  it("does not read a steady fan as speech once the floor has learned it", () => {
    let now = 9_000;
    for (let t = 0; t < 3_000; t += 33) pushPcmSamplesLevel(new Float32Array(1_600).fill(0.012), false, (now += 33));
    expect(peekLiveVoiceAudioLevels().inputLevel).toBe(0);
    expect(peekLiveVoiceAudioLevels().inputSpeaking).toBe(false);
  });
});
