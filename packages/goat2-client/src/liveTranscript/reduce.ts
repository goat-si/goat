import type { LiveV2ServerFrame, LiveV2Work } from "@goat2/contracts-rs";
import { workToLiveActivity } from "./activity.ts";
import {
  foldText,
  normalizeDisplay,
  joinSegments,
  heardPrefix,
  paragraphBreaks,
  unitEnd,
  detectLang,
} from "./normalize.ts";
import type {
  LiveTimeline,
  LiveSegment,
  LiveTimelineItem,
  LiveUtterance,
  LiveTimelineEvent,
  LiveTranscriptInput,
  CaptionInput,
} from "./types.ts";

export function createLiveTimeline(binding?: {
  sessionId: string;
  epoch: string;
  scopeRevision?: number;
}): LiveTimeline {
  return {
    items: [],
    segments: [],
    serial: 0,
    seq: 0,
    scopeRevision: 0,
    needsResync: false,
    closed: false,
    nextFlushAtMs: undefined,
    cuts: [],
    cancelledTurns: [],
    awaitingBoundary: false,
    notices: [],
    jobs: new Map(),
    ...binding,
  };
}

export function nextFlushAtMs(state: LiveTimeline) {
  return state.nextFlushAtMs;
}

function commit(
  state: LiveTimeline,
  items: readonly LiveTimelineItem[],
  segments = state.segments,
): LiveTimeline {
  if (items.length > 200) {
    items = items.slice(-200);
    const rows = new Set(items.map((i) => i.id));
    segments = segments.filter((s) => rows.has(s.row));
  }
  let due: number | undefined;
  for (const s of segments) {
    if (s.status !== "open") continue;
    const deadline = s.flush ?? s.at + 8000;
    if (due === undefined || deadline < due) due = deadline;
  }
  return { ...state, items, segments, nextFlushAtMs: due };
}

function rowFor(parts: readonly LiveSegment[]): LiveUtterance | undefined {
  const first = parts[0];
  if (!first) return;
  const source: string[] = [];
  const shown: string[] = [];
  const held: string[] = [];
  for (const part of parts) {
    source.push(part.raw);
    if (part.visible) {
      const previous = part.boundary ? shown.pop() : undefined;
      shown.push(previous ? joinSegments(previous, part.visible) : part.visible);
    }
    if (part.status === "open") held.push(part.raw.slice(part.visible.length));
  }
  const full = normalizeDisplay(shown.join(""));
  const text = foldText(full);
  const open = parts.some((p) => p.status === "open");
  const interrupted = parts.some((p) => p.status === "interrupted");
  const incomplete = parts.some((p) => p.status === "incomplete");
  return {
    kind: "utterance",
    id: first.row,
    role: first.role,
    source: source.join(""),
    text,
    held: held.join(""),
    folded: full !== text,
    startedAtMs: first.started,
    lang: detectLang(text),
    providerFinal: parts.every((p) => p.status === "final"),
    heard: first.role === "user" && parts.every((p) => p.owner === "audio"),
    state: interrupted
      ? "interrupted"
      : open
        ? first.role === "user"
          ? "interim"
          : "streaming"
        : incomplete
          ? "incomplete"
          : "final",
    paragraphBreaks: first.role === "assistant" ? paragraphBreaks(text) : [],
  };
}

// Only rematerialize changed rows. Hidden tombstones retain rev after a discard.
function project(
  state: LiveTimeline,
  segments: readonly LiveSegment[],
  rows: Set<string>,
  insertAt = state.items.length,
) {
  const items = state.items.slice();
  for (const id of rows) {
    const index = items.findIndex((i) => i.kind === "utterance" && i.id === id);
    const row = rowFor(segments.filter((s) => s.row === id && s.status !== "discarded"));
    if (index >= 0) items.splice(index, 1, ...(row ? [row] : []));
    else if (row) items.splice(insertAt++, 0, row);
  }
  const tombstones = segments.filter((s) => s.status === "discarded");
  if (tombstones.length > 200) {
    const obsolete = new Set(tombstones.slice(0, -200));
    segments = segments.filter((s) => !obsolete.has(s));
  }
  return commit(state, items, segments);
}

function change(state: LiveTimeline, fn: (s: LiveSegment) => LiveSegment): LiveTimeline {
  const rows = new Set<string>();
  const segments = state.segments.map((s) => {
    const updated = fn(s);
    if (s !== updated) rows.add(s.row);
    return updated;
  });
  return rows.size ? project(state, segments, rows) : state;
}

function advance(state: LiveTimeline, now: number, closing = false) {
  if (!closing && (state.nextFlushAtMs === undefined || state.nextFlushAtMs > now)) return state;
  return change(state, (s) => {
    if (s.status !== "open") return s;
    if (closing || now - s.at >= 8000)
      return {
        ...s,
        visible: s.raw,
        flush: undefined,
        status: !s.raw.trim() ? "discarded" : closing ? "incomplete" : "timeout",
      };
    return s.flush !== undefined && s.flush <= now ? { ...s, visible: s.raw, flush: undefined } : s;
  });
}

function interrupt(
  state: LiveTimeline,
  heard?: number,
  generation?: string,
  segmentId?: string,
  turn?: string,
  revision?: number,
) {
  const prior = state.segments.findLast(
    (s) => s.role === "assistant" && s.status === "open" && (turn === undefined || turn === s.turn),
  );
  const cut = generation ?? (segmentId ? undefined : prior?.generation);
  const next = change(state, (s) => {
    if (s.role !== "assistant" || s.status === "discarded") return s;
    // A phase cut stops output immediately. Subsequent alignment belongs to
    // the addressed segment only, even when several parts share a generation.
    const addressed = segmentId !== undefined && s.itemId === segmentId;
    if (s.status === "interrupted" && (!addressed || revision === undefined || revision < s.rev))
      return s;
    if (
      cut !== undefined
        ? s.generation !== cut
        : segmentId
          ? s.itemId !== segmentId
          : s.status !== "open" || (turn !== undefined && turn !== s.turn)
    )
      return s;
    const visible =
      heard !== undefined && (!segmentId || segmentId === s.itemId)
        ? heardPrefix(s.raw, heard)
        : s.visible;
    return {
      ...s,
      rev: addressed ? (revision ?? s.rev) : s.rev,
      status: "interrupted",
      visible,
      flush: undefined,
    };
  });
  return cut === undefined || next.cuts.includes(cut)
    ? next
    : { ...next, cuts: [...next.cuts, cut].slice(-200) };
}

type Update = LiveTranscriptInput & { rev?: number; reserve?: boolean; discard?: boolean };

function transcript(state: LiveTimeline, event: Update): LiveTimeline {
  const {
    atMs: now,
    role,
    itemId,
    utteranceId,
    turnId,
    outputGeneration: generation,
    mode,
  } = event;
  if (role === "assistant" && generation !== undefined && state.cuts.includes(generation))
    return state;
  const exact =
    itemId === undefined
      ? undefined
      : state.segments.find((s) => s.role === role && s.itemId === itemId);
  const prior =
    exact ??
    state.segments.findLast(
      (s) =>
        s.role === role &&
        s.scope === state.scopeRevision &&
        s.status === "open" &&
        (itemId === undefined ? s.itemId === undefined : s.reserved && s.itemId === undefined) &&
        (turnId === undefined || s.turn === undefined || s.turn === turnId) &&
        (s.reserved || s.generation === generation),
    );
  if (
    event.reserve &&
    !itemId &&
    state.segments.some(
      (s) =>
        s.role === role &&
        s.turn === turnId &&
        s.scope === state.scopeRevision &&
        s.status === "open",
    )
  )
    return state;
  if (prior) {
    if (
      event.reserve ||
      prior.scope !== state.scopeRevision ||
      (prior.status === "discarded" && !prior.reserved) ||
      prior.status === "interrupted"
    )
      return state;
    if (
      event.previewRevision !== undefined &&
      prior.previewRevision !== undefined &&
      event.previewRevision <= prior.previewRevision
    )
      return state;
    if (!prior.reserved && event.rev !== undefined && event.rev <= prior.rev) return state;
    if (prior.status === "final" && mode !== "final" && !event.discard) return state;
    if (prior.owner && event.sourceKind && prior.owner !== event.sourceKind && mode !== "final")
      return state;
  }
  // An empty preview from the on-device route withdraws a line its recognizer rejected, also any part the 8 s timeout
  // already settled, whether or not a newer preview of the turn is still open (realtime/ws.rs commit_composable_turn).
  if (role === "user" && mode === "replace" && !event.text && turnId !== undefined) {
    state = change(state, (s) => (s.role === "user" && s.turn === turnId && s.status === "timeout" ? { ...s, status: "discarded" } : s));
    if (!prior) return state;
  }
  const previous = state.items.at(-1);
  const tail =
    previous?.kind === "utterance"
      ? state.segments.findLast((s) => s.row === previous.id && s.status !== "discarded")
      : undefined;
  const same =
    utteranceId === undefined
      ? undefined
      : state.segments.find(
          (s) =>
            s.role === role &&
            s.utteranceId === utteranceId &&
            s.turn === turnId &&
            s.generation === generation &&
            s.scope === state.scopeRevision &&
            s.status !== "interrupted" &&
            s.status !== "discarded",
        );
  const merge =
    !prior &&
    !same &&
    itemId === undefined &&
    utteranceId === undefined &&
    tail &&
    tail.itemId === undefined &&
    tail.utteranceId === undefined &&
    tail.role === role &&
    tail.scope === state.scopeRevision &&
    tail.turn === turnId &&
    tail.generation === generation &&
    tail.status === "final" &&
    now >= tail.at &&
    now - tail.at < 2000 &&
    !/[.?!…]["’”)]?\s*$/u.test(tail.raw);
  const serial = state.serial + (prior ? 0 : 1);
  const id = prior?.id ?? (itemId ? JSON.stringify([role, itemId]) : "part-" + serial);
  const row = prior?.row ?? same?.row ?? (merge ? tail.row : id);
  let text = event.text;
  if (event.flatCodex && mode === "final" && prior && prior.raw && !text.startsWith(prior.raw)) {
    const sealed = state.segments
      .filter(
        (s) =>
          s.role === role &&
          s.turn === turnId &&
          s.scope === state.scopeRevision &&
          s.status === "final" &&
          s !== prior &&
          !s.itemId,
      )
      .map((s) => s.raw)
      .join("");
    if (sealed && text.startsWith(sealed) && text.slice(sealed.length).startsWith(prior.raw))
      text = text.slice(sealed.length);
  }
  const before = prior?.raw ?? "";
  const append =
    mode === "append" ||
    (mode === "legacy_unknown" && !(before.length >= 4 && text.startsWith(before)));
  const raw = append ? before + text : mode === "final" && !text.trim() ? before : text;
  const discarded = event.discard || (!event.reserve && !raw.trim() && !append);
  const end = unitEnd(raw);
  const wasVisible = prior?.visible ?? "";
  const visible =
    mode === "final"
      ? raw
      : raw.slice(0, Math.max(end, raw.startsWith(wasVisible) ? wasVisible.length : 0));
  const flush =
    visible.length === raw.length || discarded
      ? undefined
      : prior?.flush !== undefined && end <= prior.visible.length
        ? prior.flush
        : now + 180;
  const segment: LiveSegment = {
    id,
    row,
    role,
    itemId,
    utteranceId,
    generation,
    turn: turnId,
    rev: event.rev ?? (prior?.rev ?? 0) + 1,
    raw,
    visible,
    started: prior?.started ?? now,
    at: now,
    flush,
    status: discarded ? "discarded" : mode === "final" ? "final" : "open",
    owner: prior?.owner ?? event.sourceKind,
    boundary: prior?.boundary ?? !!merge,
    scope: state.scopeRevision,
    reserved: event.reserve ?? false,
    previewRevision: event.previewRevision,
  };
  const segments = prior
    ? state.segments.map((s) => (s === prior ? segment : s))
    : [...state.segments, segment];
  let insertAt = state.items.length;
  if (prior?.reserved && prior.status === "discarded") {
    // An expired empty reservation is hidden, but its segment still anchors
    // speech order even if the provider completed the reply first.
    const laterRows = new Set(
      state.segments.slice(state.segments.indexOf(prior) + 1).map((s) => s.row),
    );
    const following = state.items.findIndex((i) => i.kind === "utterance" && laterRows.has(i.id));
    if (following >= 0) insertAt = following;
  }
  if (
    !prior &&
    event.rev === undefined &&
    role === "user" &&
    mode === "final" &&
    !event.reserve &&
    tail?.role === "assistant" &&
    tail.status === "open" &&
    now - tail.started < 5000
  )
    insertAt--;
  return project({ ...state, serial }, segments, new Set([row]), insertAt);
}

function caption(state: LiveTimeline, c: CaptionInput, atMs: number) {
  if (c.op === "interrupt") {
    const old = state.segments.find((s) => s.itemId === c.segmentId && s.role === c.role);
    if (c.role !== "assistant") return { ...state, needsResync: true };
    if (old && old.rev >= c.rev) return state;
    return interrupt(state, c.heardChars, c.outputGeneration, c.segmentId, c.turnId, c.rev);
  }
  if ((c.op === "append" || c.op === "replace") && c.text == null)
    return { ...state, needsResync: true };
  return transcript(state, {
    role: c.role,
    itemId: c.segmentId,
    utteranceId: c.utteranceId,
    turnId: c.turnId,
    outputGeneration: c.outputGeneration,
    text: c.text ?? "",
    mode: c.op === "discard" ? "replace" : c.op,
    discard: c.op === "discard",
    atMs,
    rev: c.rev,
  });
}

function upsert(state: LiveTimeline, item: LiveTimelineItem) {
  const index = state.items.findIndex((i) => i.kind === item.kind && i.id === item.id);
  const old = state.items[index];
  if (old?.kind === "activity" && item.kind === "activity" && old.revision >= item.revision)
    return state;
  return commit(state, index < 0 ? [...state.items, item] : state.items.with(index, item));
}

function work(state: LiveTimeline, w: LiveV2Work, now: number) {
  if ((state.jobs.get(w.jobId) ?? -1) >= w.revision) return state;
  const jobs = new Map(state.jobs);
  jobs.set(w.jobId, w.revision);
  const first = jobs.keys().next().value;
  if (jobs.size > 200 && first !== undefined) jobs.delete(first);
  const old = state.items.find((i) => i.kind === "activity" && i.id === w.jobId);
  const item = workToLiveActivity(w, now, old?.kind === "activity" ? old : undefined);
  return { ...(item ? upsert(state, item) : state), jobs };
}

function frame(state: LiveTimeline, f: LiveV2ServerFrame, atMs: number): LiveTimeline {
  const { payload: p, sessionId, epoch, scopeRevision, seq } = f;
  if (
    f.v !== 2 ||
    (state.sessionId !== undefined && (sessionId !== state.sessionId || epoch !== state.epoch)) ||
    scopeRevision < state.scopeRevision
  )
    return state;
  if (p.kind === "snapshot") {
    if (
      p.throughSeq < state.seq ||
      (state.seq > 0 && p.throughSeq === state.seq && !state.needsResync)
    )
      return state;
    let restored: LiveTimeline = {
      ...createLiveTimeline({ sessionId, epoch, scopeRevision }),
      seq: p.throughSeq,
      serial: state.serial,
    };
    // Snapshot entries carry complete raw text, not deltas. Seed every part
    // before cutting any generation, so sibling parts cannot suppress each other.
    const parts = [...p.recentFinals, ...p.activeSegments].sort((a, b) => a.firstSeq - b.firstSeq);
    if (
      parts.some(
        ({ caption: c }) => c.text == null || (c.op === "interrupt" && c.role !== "assistant"),
      )
    )
      return { ...state, needsResync: true };
    const cuts = new Set(p.generations.filter((g) => g.cut).map((g) => g.outputGeneration));
    for (const { caption: c } of parts) {
      if (c.op === "interrupt" && c.outputGeneration !== undefined) cuts.add(c.outputGeneration);
    }
    for (const { caption: c } of parts) {
      restored = caption(restored, c.op === "interrupt" ? { ...c, op: "final" } : c, atMs);
    }
    for (const { caption: c } of parts) {
      if (
        c.role === "assistant" &&
        (c.op === "interrupt" || (c.outputGeneration !== undefined && cuts.has(c.outputGeneration)))
      )
        restored = interrupt(
          restored,
          c.heardChars,
          c.outputGeneration,
          c.segmentId,
          c.turnId,
          c.rev,
        );
    }
    restored = { ...restored, cuts: [...cuts] };
    for (const job of p.jobs) restored = work(restored, job, atMs);
    return { ...restored, notices: p.notices };
  }
  if (seq <= state.seq) return state;
  // A dropped delta must never suppress revocation or keep a closed session alive.
  if (p.kind === "closed")
    return {
      ...advance(state, atMs, true),
      sessionId,
      epoch,
      scopeRevision,
      seq,
      needsResync: false,
      closed: true,
      error: p,
    };
  if (state.needsResync || seq !== state.seq + 1)
    return { ...state, sessionId, epoch, needsResync: true };
  let next: LiveTimeline = { ...state, sessionId, epoch, scopeRevision, seq };
  if (scopeRevision !== state.scopeRevision && state.seq > 0)
    next = upsert(advance(next, atMs, true), {
      kind: "marker",
      marker: "target_changed",
      id: "scope-" + scopeRevision,
      atMs,
    });
  switch (p.kind) {
    case "caption":
      return caption(next, p, atMs);
    case "work":
      return work(next, p, atMs);
    case "error":
      return { ...next, error: p };
    case "phase": {
      next = { ...next, phase: p };
      if (p.output === "cut")
        next = interrupt(next, undefined, p.outputGeneration, undefined, p.turnId);
      return p.input === "speech"
        ? transcript(next, {
            role: "user",
            turnId: p.turnId,
            mode: "append",
            text: "",
            atMs,
            reserve: true,
          })
        : next;
    }
  }
}

export function reduceLiveTimeline(state: LiveTimeline, event: LiveTimelineEvent): LiveTimeline {
  if (state.closed) return state;
  const now =
    event.kind === "tick"
      ? event.nowMs
      : event.kind === "activity"
        ? event.activity.startedAtMs
        : event.kind === "marker"
          ? event.marker.atMs
          : event.atMs;
  const next = advance(state, now);
  switch (event.kind) {
    case "frame":
      return frame(next, event.frame, now);
    case "transcript":
      if (event.role === "assistant" && event.flatCodex) {
        // v1 may stamp buffered assistant data with the new turn after an ack.
        // Wait for an actual boundary. Time alone never authorizes a late tail.
        if (next.awaitingBoundary)
          return event.mode === "final" ? { ...next, awaitingBoundary: false } : next;
        if (event.turnId && next.cancelledTurns.includes(event.turnId)) return next;
      }
      return transcript(next, event);
    case "turn_started":
      return next.cancelledTurns.includes(event.turnId)
        ? next
        : { ...next, awaitingBoundary: false };
    case "speech_start":
      return transcript(next, { ...event, mode: "append", text: "", reserve: true });
    case "barge_in": {
      const cut = interrupt(next, event.heardChars);
      return event.cancelledTurn === undefined
        ? cut
        : {
            ...cut,
            awaitingBoundary: true,
            cancelledTurns: [...cut.cancelledTurns, event.cancelledTurn].slice(-200),
          };
    }
    case "activity":
      return upsert(next, event.activity);
    case "marker":
      return upsert(
        event.marker.marker === "target_changed" ? advance(next, now, true) : next,
        event.marker,
      );
    case "tick":
      return next;
    case "call_end":
      return { ...advance(next, now, true), closed: true };
  }
}
