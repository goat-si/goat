import { expect, it } from "vitest";
import type { LiveV2Payload, LiveV2Work, LiveV2Caption } from "@goat2/contracts-rs";
import { liveTranscriptFixtures } from "../testing/liveTranscriptFixtures.ts";
import {
  createLiveTimeline,
  reduceLiveTimeline,
  normalizeDisplay,
  nextFlushAtMs,
  type LiveTimeline,
  type LiveTimelineEvent,
} from "./index.ts";

function rows(state: LiveTimeline) {
  return state.items.filter((i) => i.kind === "utterance");
}
function play(events: LiveTimelineEvent[]) {
  return events.reduce(reduceLiveTimeline, createLiveTimeline());
}
const tick = (nowMs: number): LiveTimelineEvent => ({ kind: "tick", nowMs });
const word = (text: string, atMs = 0): LiveTimelineEvent => ({
  kind: "transcript",
  role: "assistant",
  text,
  mode: "append",
  atMs,
});
for (const [name, { events, text }] of Object.entries(liveTranscriptFixtures)) {
  it(name, () => {
    const state = play(events);
    const items = rows(reduceLiveTimeline(state, tick(500)));
    expect(items.map((i) => i.text)).toEqual(text);
    const first = items[0]!;
    if (name === "F2") expect(first.providerFinal).toBe(true);
    if (name === "F7" || name === "F8") expect(first.state).toBe("interrupted");
    if (name === "F11") {
      expect(first.text.length).toBe(700);
      expect(first.paragraphBreaks).toHaveLength(2);
      for (const offset of first.paragraphBreaks) expect(first.text[offset - 1]).toBe(".");
    }
    if (name === "F13") {
      expect(first.state).toBe("final");
      expect(first.providerFinal).toBe(false);
    }
    if (name === "F14") expect(state.segments.length).toBe(200);
    if (name === "F15")
      for (const n of [1, 2]) {
        const partial = play(events.slice(0, n));
        expect(rows(partial)[0]?.text).toBe("");
        expect(nextFlushAtMs(partial)).toBe(180);
        expect(rows(reduceLiveTimeline(partial, tick(179)))[0]?.text).toBe("");
      }
  });
}

const cap: LiveV2Caption = {
  turnId: "t",
  role: "assistant",
  outputGeneration: "g",
  segmentId: "p",
  utteranceId: "u",
  rev: 1,
  op: "append",
  text: "one",
};
function frame(seq: number, payload: LiveV2Payload, epoch = "e"): LiveTimelineEvent {
  return {
    kind: "frame",
    atMs: seq,
    frame: { v: 2, sessionId: "s", epoch, scopeRevision: 1, seq, payload },
  };
}
const caption = (seq: number, patch: Partial<LiveV2Caption> = {}) =>
  frame(seq, { kind: "caption", ...cap, rev: seq, ...patch });
it("pins the epoch, ignores stale rev/seq, blocks gaps and resumes from ordered snapshot", () => {
  const first = play([caption(1)]);
  expect(reduceLiveTimeline(first, caption(1))).toBe(first);
  expect(reduceLiveTimeline(first, frame(2, { kind: "caption", ...cap }, "other"))).toBe(first);
  const gap = play([caption(1), caption(2, { rev: 1, text: "bad" }), caption(4), caption(3)]);
  expect(gap.needsResync).toBe(true);
  expect(rows(gap)[0]?.source).toBe("one");
  const recovered = reduceLiveTimeline(
    gap,
    frame(4, {
      kind: "snapshot",
      throughSeq: 4,
      activeSegments: [
        { firstSeq: 1, caption: { ...cap, op: "replace", text: "one two", rev: 4 } },
      ],
      recentFinals: [
        {
          firstSeq: 2,
          caption: { ...cap, role: "user", segmentId: "usr", op: "final", text: "U" },
        },
      ],
      generations: [],
      jobs: [],
      notices: [],
    }),
  );
  const next = reduceLiveTimeline(recovered, caption(5, { op: "final", text: "" }));
  expect(rows(next).map((r) => r.text)).toEqual(["one two", "U"]);
  expect(next.items[1]).toBe(recovered.items[1]);
  expect(rows(next)[0]?.providerFinal).toBe(true);
});
it("separates segment final order, grouped utterances and late corrections", () => {
  const state = play([
    caption(1),
    caption(2, { segmentId: "q", text: " two" }),
    caption(3, { segmentId: "q", op: "final", text: "" }),
    caption(4, { op: "final", text: "ONE" }),
    caption(5, { op: "final", rev: 3, text: "old" }),
    caption(6, { op: "final", text: "One" }),
  ]);
  expect(state.segments).toHaveLength(2);
  expect(rows(state).map((i) => i.text)).toEqual(["One two"]);
  expect(rows(play([caption(1), caption(2, { op: "discard" }), caption(3)]))).toHaveLength(0);
});
it("reserves VAD position, cuts only the played generation before normalization and drops late output", () => {
  const state = play([
    frame(1, {
      kind: "phase",
      turnId: "t",
      input: "speech",
      output: "playing",
      outputGeneration: "g",
    }),
    caption(2, { text: "a    bb cc" }),
    caption(3, { op: "interrupt", heardChars: 5 }),
    caption(4, { segmentId: "late" }),
    caption(5, { role: "user", segmentId: "p", op: "final", text: "U" }),
    caption(6, { segmentId: "next", outputGeneration: "new", op: "final", text: "new" }),
  ]);
  expect(rows(state).map((i) => i.text)).toEqual(["U", "a", "new"]);
});
it("maps work by evidence and revision without promoting proposals", () => {
  const job: LiveV2Work = {
    jobId: "j",
    targetRef: "ref",
    title: "read",
    summary: "a\nb\nc\nd\ne\nf",
    actions: ["open"],
    links: [{ kind: "preview", targetRef: "preview", label: "p" }],
    revision: 1,
    state: "proposed",
  };
  const update = (seq: number, state: LiveV2Work["state"], revision = seq) =>
    frame(seq, { kind: "work", ...job, state, revision });
  const s = play([update(1, "proposed"), update(2, "running", 0)]);
  expect(s.items).toHaveLength(0);
  const pending = reduceLiveTimeline(s, update(3, "needs_confirmation"));
  expect(pending.items[0]).toMatchObject({
    id: "j",
    state: "needs_approval",
    detail: "a\nb\nc\nd\ne",
    preview: { targetRef: "preview" },
  });
  const done = reduceLiveTimeline(pending, update(4, "succeeded"));
  expect(done.items[0]).toMatchObject({ id: "j", state: "done", startedAtMs: 3 });
  expect(reduceLiveTimeline(done, update(5, "running", 2)).items[0]).toBe(done.items[0]);
});
it("uses a strict pause threshold and respects provider ids and sentence boundaries", () => {
  const a = { kind: "transcript", role: "user", mode: "final", text: "네", atMs: 0 } as const;
  expect(rows(play([a, { ...a, atMs: 1999 }]))[0]?.text).toBe("네 네");
  expect(rows(play([a, { ...a, atMs: 2000 }]))).toHaveLength(2);
  expect(rows(play([{ ...a, text: "네." }, a]))).toHaveLength(2);
  expect(
    rows(
      play([
        { ...a, itemId: "a" },
        { ...a, itemId: "b" },
      ]),
    ),
  ).toHaveLength(2);
});
it("preserves randomized split UTF-16 text for both roles, including empty finals", () => {
  let seed = 71;
  function random() {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return seed;
  }
  const input = ["very very good 👩‍💻 한 test. PR #42, 확인해 줘", "네, 네. 오늘\n날씨 á 🇰🇷"];
  for (let trial = 0; trial < 64; trial++) {
    const pending = input.slice();
    let state = createLiveTimeline();
    while (pending.some(Boolean)) {
      const n = pending[0] && (!pending[1] || random() % 2 === 0) ? 0 : 1;
      const text = pending[n]!.slice(0, 1 + (random() % 5));
      pending[n] = pending[n]!.slice(text.length);
      state = reduceLiveTimeline(state, {
        kind: "transcript",
        role: n ? "user" : "assistant",
        mode: "append",
        text,
        atMs: 0,
      });
    }
    for (const role of ["user", "assistant"] as const) {
      state = reduceLiveTimeline(state, {
        kind: "transcript",
        role,
        mode: "final",
        text: "",
        atMs: 1,
      });
      const row = rows(state).find((i) => i.role === role);
      const raw = input[role === "assistant" ? 0 : 1]!;
      expect(row?.source).toBe(raw);
      expect(row?.text).toBe(normalizeDisplay(raw));
    }
  }
});
it("folds at sentence boundaries and retains source for expansion", () => {
  const text = "This is a sentence. ".repeat(300);
  const row = rows(play([word(text)]))[0]!;
  expect(row.folded).toBe(true);
  expect(row.source).toBe(text);
  expect(row.text.length).toBeLessThanOrEqual(4000);
  expect(row.text.startsWith("This")).toBe(true);
  expect(row.paragraphBreaks[0]).toBeGreaterThanOrEqual(420);
});

it("does not consume caption revisions or duplicate a row on repeated speech phases", () => {
  const speech = { kind: "phase", turnId: "t", input: "speech", output: "idle" } as const;
  const state = play([
    frame(1, speech),
    caption(2, { rev: 1, role: "user", text: "Hi!" }),
    frame(3, speech),
  ]);
  expect(rows(state).map((r) => r.text)).toEqual(["Hi!"]);
});
it("ends on a terminal frame even when a caption was lost", () => {
  const end = frame(4, { kind: "closed", code: "revoked", recoverable: false });
  const state = play([caption(1), caption(3), end]);
  expect(state.closed).toBe(true);
  expect(state.error?.code).toBe("revoked");
  expect(rows(state)[0]?.state).toBe("incomplete");
});
it("does not resurrect a cut after a phase arrives before a late caption", () => {
  const state = play([
    caption(1),
    frame(2, {
      kind: "phase",
      input: "listening",
      output: "cut",
      turnId: "t",
      outputGeneration: "g",
    }),
    caption(3, { op: "final", text: "late" }),
  ]);
  expect(rows(state)[0]?.state).toBe("interrupted");
  expect(rows(state)[0]?.text).toBe("");
});
it("preserves unrelated visible rows when a repeated snapshot arrives", () => {
  const snapshot = frame(1, {
    kind: "snapshot",
    throughSeq: 1,
    recentFinals: [{ firstSeq: 1, caption: { ...cap, op: "final" } }],
    activeSegments: [],
    generations: [],
    jobs: [],
    notices: [],
  });
  const state = play([snapshot]);
  expect(reduceLiveTimeline(state, snapshot)).toBe(state);
});
it("keeps all words on long single-token inputs behind an explicit fold", () => {
  const text = "한".repeat(2000);
  const item = rows(play([word(text), tick(180)]))[0]!;
  expect(item.folded).toBe(true);
  expect(item.source).toBe(text);
  expect(item.text.length).toBeLessThanOrEqual(4000);
});

it("applies delayed alignment after phase cut exactly once per revision", () => {
  const state = play([
    caption(1, { text: "a    b c d" }),
    frame(2, { kind: "phase", turnId: "t", outputGeneration: "g", input: "speech", output: "cut" }),
    caption(3, { op: "interrupt", heardChars: 5 }),
    caption(4, { rev: 2, op: "interrupt", heardChars: 8 }),
  ]);
  const [row] = rows(state);
  expect(row?.text).toBe("a");
  expect(row?.state).toBe("interrupted");
  expect(state.segments[0]?.rev).toBe(3);
  expect(row?.providerFinal).toBe(false);
});

it("recovers a self-contained interrupt and honors snapshot cuts even on a final", () => {
  for (const op of ["interrupt", "final"] as const) {
    const text = "a    b c d";
    const c = { ...cap, op, text, ...(op === "interrupt" ? { heardChars: 5 } : {}) };
    const snapshot = frame(4, {
      kind: "snapshot",
      throughSeq: 4,
      activeSegments: [],
      recentFinals: [{ firstSeq: 1, caption: c }],
      generations: [{ turnId: "t", outputGeneration: "g", cut: true }],
      jobs: [],
      notices: [],
    });
    const state = play([snapshot, caption(5, { op: "final", text: "late" })]);
    expect(rows(state)).toHaveLength(1);
    expect(rows(state)[0]).toMatchObject({
      text: op === "interrupt" ? "a" : "a b c d",
      state: "interrupted",
      held: "",
      providerFinal: false,
    });
  }
});
it("handles multiple cut parts and preserves standalone interrupt text without an offset", () => {
  const snapshot = frame(3, {
    kind: "snapshot",
    throughSeq: 3,
    activeSegments: [],
    recentFinals: ["Hi", " there"].map((text, i) => ({
      firstSeq: i + 1,
      caption: { ...cap, op: "interrupt", segmentId: String(i), text },
    })),
    generations: [],
    jobs: [],
    notices: [],
  });
  expect(rows(play([snapshot]))[0]).toMatchObject({
    text: "Hi there",
    state: "interrupted",
    providerFinal: false,
  });
});
it("applies alignment independently to each snapshot segment in a cut generation", () => {
  const snapshot = frame(3, {
    kind: "snapshot",
    throughSeq: 3,
    activeSegments: [],
    recentFinals: ["one", " two unheard"].map((text, i) => ({
      firstSeq: i + 1,
      caption: { ...cap, op: "interrupt", segmentId: String(i), text, heardChars: i === 0 ? 3 : 4 },
    })),
    generations: [{ turnId: "t", outputGeneration: "g", cut: true }],
    jobs: [],
    notices: [],
  });
  expect(rows(play([snapshot]))[0]).toMatchObject({
    text: "one two",
    state: "interrupted",
    providerFinal: false,
  });
});

it("never upgrades a user interrupt to an authoritative final", () => {
  const c = { ...cap, role: "user", op: "interrupt", text: "hello" } as const;
  const snapshot = frame(2, {
    kind: "snapshot",
    throughSeq: 2,
    activeSegments: [],
    recentFinals: [{ firstSeq: 1, caption: c }],
    generations: [],
    jobs: [],
    notices: [],
  });
  for (const event of [frame(1, { kind: "caption", ...c }), snapshot]) {
    const state = play([event]);
    expect(rows(state)).toEqual([]);
    expect(state.needsResync).toBe(true);
  }
});
it("applies aligned heardChars on a snapshot final only when its generation was cut", () => {
  for (const cut of [true, false]) {
    const snapshot = frame(2, {
      kind: "snapshot",
      throughSeq: 2,
      activeSegments: [],
      recentFinals: [
        { firstSeq: 1, caption: { ...cap, op: "final", text: "one two unheard", heardChars: 7 } },
      ],
      generations: [{ turnId: "t", outputGeneration: "g", cut }],
      jobs: [],
      notices: [],
    });
    expect(rows(play([snapshot]))[0]).toMatchObject({
      text: cut ? "one two" : "one two unheard",
      providerFinal: !cut,
      state: cut ? "interrupted" : "final",
    });
  }
});

it("withdraws a rejected on-device line even after the timeout settled its preview", () => {
  const preview = (text: string, atMs: number, turnId = "7"): LiveTimelineEvent => ({ kind: "transcript", role: "user", turnId, text, mode: "replace", sourceKind: "audio", atMs });
  const settled = reduceLiveTimeline(play([preview("시청해 주셔서", 0)]), tick(9_000));
  expect(rows(settled).map((r) => r.text)).toEqual(["시청해 주셔서"]);
  // The host clears a preview whose final it rejected with an empty preview of the same turn.
  expect(rows(reduceLiveTimeline(settled, preview("", 9_500)))).toEqual([]);
  // Another turn's empty preview leaves the line alone.
  expect(rows(reduceLiveTimeline(settled, preview("", 9_500, "8"))).map((r) => r.text)).toEqual(["시청해 주셔서"]);
});

it("withdraws every settled part of a rejected on-device turn, also while a newer preview of it is open", () => {
  const preview = (text: string, atMs: number): LiveTimelineEvent => ({ kind: "transcript", role: "user", turnId: "9", text, mode: "replace", sourceKind: "audio", atMs });
  const timedOut = reduceLiveTimeline(play([preview("시청해 주셔서", 0)]), tick(9_000));
  const reopened = reduceLiveTimeline(timedOut, preview("시청해 주셔서 감사", 9_100));
  expect(rows(reopened).length).toBeGreaterThan(0);
  expect(rows(reduceLiveTimeline(reopened, preview("", 9_500)))).toEqual([]);
});

it("marks a user line heard only when every part came from a recognizer", () => {
  const heard = play([{ kind: "transcript", role: "user", itemId: "a", text: "안녕", mode: "final", sourceKind: "audio", atMs: 0 }]);
  const typed = play([{ kind: "transcript", role: "user", itemId: "b", text: "안녕", mode: "final", sourceKind: "text", atMs: 0 }]);
  const unknown = play([{ kind: "transcript", role: "user", itemId: "c", text: "안녕", mode: "final", atMs: 0 }]);
  expect([rows(heard)[0]?.heard, rows(typed)[0]?.heard, rows(unknown)[0]?.heard]).toEqual([true, false, false]);
});
