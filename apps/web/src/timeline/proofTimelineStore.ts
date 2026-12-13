// External store for ProofTimelineCard (useSyncExternalStore; zero React useEffect hooks).
// Handles authenticated fetching of `/api/control/proofs/{threadId}` and bounded object-URL
// frame previews with automatic timer and URL.revokeObjectURL cleanup on last unsubscribe.
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";

export type ProofSurface = "browser" | "desktop" | "phone";
export type ProofChapterOutcome =
  | "confirmed"
  | "refused"
  | "partial"
  | "unverifiable"
  | "unknown_outcome";

export interface ProofChapter {
  readonly chapterId: string;
  readonly index: number;
  readonly surface: ProofSurface;
  readonly method: string;
  readonly verb: string;
  readonly targetLabel?: string | undefined;
  readonly outcome: ProofChapterOutcome;
  readonly errorCode?: string | undefined;
  readonly durationMs: number;
  readonly frameRef?: string | undefined;
}

export interface ProofTimelineRecord {
  readonly proofId: string;
  readonly threadId: string;
  readonly cellId: string;
  readonly title?: string | undefined;
  readonly status: string;
  readonly createdAtMs: number;
  readonly totalDurationMs: number;
  readonly surfaces: ReadonlyArray<ProofSurface>;
  readonly chapters: ReadonlyArray<ProofChapter>;
}

export interface ProofTimelineSnapshot {
  readonly status: "idle" | "loading" | "ready" | "empty" | "error";
  readonly record: ProofTimelineRecord | null;
  readonly activeIndex: number;
  readonly playing: boolean;
  readonly frameUrl: string | null;
  readonly frameLoading: boolean;
}

const EMPTY_SNAPSHOT: ProofTimelineSnapshot = {
  status: "idle",
  record: null,
  activeIndex: 0,
  playing: false,
  frameUrl: null,
  frameLoading: false,
};

export interface ProofTimelineController {
  readonly subscribe: (listener: () => void) => () => void;
  readonly getSnapshot: () => ProofTimelineSnapshot;
  readonly selectChapter: (index: number) => void;
  readonly stepPrev: () => void;
  readonly stepNext: () => void;
  readonly togglePlay: () => void;
  readonly dispose: () => void;
}

export interface ProofTimelineFetchDeps {
  readonly httpBase?: string | null | undefined;
  readonly token?: string | null | undefined;
  readonly fetchFn?: typeof fetch | undefined;
  readonly createObjectUrl?: ((blob: Blob) => string) | undefined;
  readonly revokeObjectUrl?: ((url: string) => void) | undefined;
  readonly stepIntervalMs?: number | undefined;
}

const DEFAULT_PLAY_STEP_MS = 1_200;

function isRecord(value: unknown): value is Readonly<Record<string, unknown>> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function parseProofList(raw: unknown): ReadonlyArray<ProofTimelineRecord> {
  if (!isRecord(raw) || !Array.isArray(raw.proofs)) return [];
  const out: ProofTimelineRecord[] = [];
  for (const item of raw.proofs) {
    if (!isRecord(item)) continue;
    if (
      typeof item.proofId !== "string" ||
      typeof item.threadId !== "string" ||
      typeof item.cellId !== "string" ||
      !Array.isArray(item.chapters)
    ) {
      continue;
    }
    const chapters: ProofChapter[] = [];
    for (const ch of item.chapters) {
      if (!isRecord(ch)) continue;
      if (
        typeof ch.chapterId !== "string" ||
        typeof ch.index !== "number" ||
        typeof ch.method !== "string" ||
        typeof ch.verb !== "string" ||
        typeof ch.durationMs !== "number"
      ) {
        continue;
      }
      const surface: ProofSurface =
        ch.surface === "browser" || ch.surface === "phone" ? ch.surface : "desktop";
      const outcome: ProofChapterOutcome =
        ch.outcome === "confirmed" ||
        ch.outcome === "refused" ||
        ch.outcome === "partial" ||
        ch.outcome === "unknown_outcome"
          ? ch.outcome
          : "unverifiable";
      chapters.push({
        chapterId: ch.chapterId,
        index: ch.index,
        surface,
        method: ch.method,
        verb: ch.verb,
        ...(typeof ch.targetLabel === "string" ? { targetLabel: ch.targetLabel } : {}),
        outcome,
        ...(typeof ch.errorCode === "string" ? { errorCode: ch.errorCode } : {}),
        durationMs: ch.durationMs,
        ...(typeof ch.frameRef === "string" ? { frameRef: ch.frameRef } : {}),
      });
    }
    const surfaces: ProofSurface[] = Array.isArray(item.surfaces)
      ? item.surfaces.filter(
          (s): s is ProofSurface => s === "browser" || s === "desktop" || s === "phone",
        )
      : [];
    out.push({
      proofId: item.proofId,
      threadId: item.threadId,
      cellId: item.cellId,
      ...(typeof item.title === "string" ? { title: item.title } : {}),
      status: typeof item.status === "string" ? item.status : "completed",
      createdAtMs: typeof item.createdAtMs === "number" ? item.createdAtMs : 0,
      totalDurationMs: typeof item.totalDurationMs === "number" ? item.totalDurationMs : 0,
      surfaces,
      chapters,
    });
  }
  return out;
}

/**
 * Create a self-contained proof timeline controller for one `(threadId, cellId)` pair.
 * Starts fetching on the first subscriber and cleans up timers + blob URLs when all
 * subscribers disconnect.
 */
export function createProofTimelineController(
  threadId: string,
  cellId: string,
  initialRecord?: ProofTimelineRecord | null,
  deps: ProofTimelineFetchDeps = {},
): ProofTimelineController {
  const fetchImpl = deps.fetchFn ?? globalThis.fetch;
  const createUrl =
    deps.createObjectUrl ??
    ((blob: Blob) =>
      typeof URL !== "undefined" && typeof URL.createObjectURL === "function"
        ? URL.createObjectURL(blob)
        : "");
  const revokeUrl =
    deps.revokeObjectUrl ??
    ((url: string) => {
      if (typeof URL !== "undefined" && typeof URL.revokeObjectURL === "function") {
        URL.revokeObjectURL(url);
      }
    });
  const stepMs = deps.stepIntervalMs ?? DEFAULT_PLAY_STEP_MS;

  const listeners = new Set<() => void>();
  const frameUrls = new Map<string, string>();
  const inflightFrames = new Set<string>();
  let playTimer: ReturnType<typeof setInterval> | null = null;
  let fetchStarted = false;
  let disposed = false;
  let lifecycleEpoch = 0;

  let snapshot: ProofTimelineSnapshot = initialRecord
    ? {
        status: initialRecord.chapters.length > 0 ? "ready" : "empty",
        record: initialRecord,
        activeIndex: 0,
        playing: false,
        frameUrl: null,
        frameLoading: false,
      }
    : EMPTY_SNAPSHOT;

  const emit = (next: ProofTimelineSnapshot) => {
    snapshot = next;
    for (const listener of listeners) listener();
  };

  const resolveEndpoint = () => {
    const httpBase = deps.httpBase !== undefined ? deps.httpBase : hostHttpBase();
    const token = deps.token !== undefined ? deps.token : hostAuthToken();
    return { httpBase, token };
  };

  const stopTimer = () => {
    if (playTimer !== null) {
      globalThis.clearInterval(playTimer);
      playTimer = null;
    }
  };

  const ensureFrameLoaded = (record: ProofTimelineRecord, index: number) => {
    const chapter = record.chapters[index];
    const frameRef = chapter?.frameRef;
    if (!frameRef) {
      if (snapshot.frameUrl !== null || snapshot.frameLoading) {
        emit({ ...snapshot, frameUrl: null, frameLoading: false });
      }
      return;
    }
    const cached = frameUrls.get(frameRef);
    if (cached !== undefined) {
      if (snapshot.frameUrl !== cached || snapshot.frameLoading) {
        emit({ ...snapshot, frameUrl: cached, frameLoading: false });
      }
      return;
    }
    const { httpBase, token } = resolveEndpoint();
    if (!httpBase || !token || typeof fetchImpl !== "function") {
      emit({ ...snapshot, frameUrl: null, frameLoading: false });
      return;
    }
    if (inflightFrames.has(frameRef)) {
      if (!snapshot.frameLoading) {
        emit({ ...snapshot, frameUrl: null, frameLoading: true });
      }
      return;
    }
    inflightFrames.add(frameRef);
    emit({ ...snapshot, frameUrl: null, frameLoading: true });
    const base = httpBase.replace(/\/+$/, "");
    const url = `${base}/api/control/proofs/${encodeURIComponent(threadId)}/frames/${encodeURIComponent(frameRef)}`;
    const fetchEpoch = lifecycleEpoch;
    void fetchImpl(url, {
      method: "GET",
      headers: { authorization: `Bearer ${token}` },
    })
      .then(async (resp) => {
        if (!resp.ok || disposed || fetchEpoch !== lifecycleEpoch) return null;
        const blob = await resp.blob();
        if (disposed || fetchEpoch !== lifecycleEpoch) return null;
        return createUrl(blob);
      })
      .then((objectUrl) => {
        inflightFrames.delete(frameRef);
        if (disposed || fetchEpoch !== lifecycleEpoch) {
          if (objectUrl) revokeUrl(objectUrl);
          return;
        }
        if (objectUrl) {
          const prevUrl = frameUrls.get(frameRef);
          if (prevUrl && prevUrl !== objectUrl) revokeUrl(prevUrl);
          frameUrls.set(frameRef, objectUrl);
        }
        const currentChapter = snapshot.record?.chapters[snapshot.activeIndex];
        if (currentChapter?.frameRef === frameRef) {
          emit({
            ...snapshot,
            frameUrl: objectUrl || null,
            frameLoading: false,
          });
        }
      })
      .catch(() => {
        inflightFrames.delete(frameRef);
        if (!disposed && snapshot.record?.chapters[snapshot.activeIndex]?.frameRef === frameRef) {
          emit({ ...snapshot, frameUrl: null, frameLoading: false });
        }
      });
  };

  const loadList = () => {
    if (fetchStarted || initialRecord) {
      if (snapshot.record) ensureFrameLoaded(snapshot.record, snapshot.activeIndex);
      return;
    }
    fetchStarted = true;
    const { httpBase, token } = resolveEndpoint();
    if (!httpBase || !token || typeof fetchImpl !== "function") {
      emit({ ...snapshot, status: "empty" });
      return;
    }
    emit({ ...snapshot, status: "loading" });
    const base = httpBase.replace(/\/+$/, "");
    void fetchImpl(`${base}/api/control/proofs/${encodeURIComponent(threadId)}`, {
      method: "GET",
      headers: { authorization: `Bearer ${token}` },
    })
      .then(async (resp) => {
        if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
        return parseProofList(await resp.json());
      })
      .then((proofs) => {
        if (disposed) return;
        const matched =
          proofs.find((p) => p.cellId === cellId) ??
          proofs.find((p) => p.proofId === `proof_${cellId}`) ??
          null;
        if (!matched || matched.chapters.length === 0) {
          emit({
            status: "empty",
            record: null,
            activeIndex: 0,
            playing: false,
            frameUrl: null,
            frameLoading: false,
          });
          return;
        }
        emit({
          status: "ready",
          record: matched,
          activeIndex: 0,
          playing: false,
          frameUrl: null,
          frameLoading: false,
        });
        ensureFrameLoaded(matched, 0);
      })
      .catch(() => {
        if (disposed) return;
        emit({
          status: "error",
          record: null,
          activeIndex: 0,
          playing: false,
          frameUrl: null,
          frameLoading: false,
        });
      });
  };

  const selectChapter = (nextIndex: number) => {
    const rec = snapshot.record;
    if (!rec || rec.chapters.length === 0) return;
    const clamped = Math.max(0, Math.min(nextIndex, rec.chapters.length - 1));
    emit({
      ...snapshot,
      activeIndex: clamped,
      frameUrl: null,
      frameLoading: false,
    });
    ensureFrameLoaded(rec, clamped);
  };

  const stepPrev = () => {
    const rec = snapshot.record;
    if (!rec || rec.chapters.length === 0) return;
    const next = snapshot.activeIndex > 0 ? snapshot.activeIndex - 1 : rec.chapters.length - 1;
    selectChapter(next);
  };

  const stepNext = () => {
    const rec = snapshot.record;
    if (!rec || rec.chapters.length === 0) return;
    const next = (snapshot.activeIndex + 1) % rec.chapters.length;
    selectChapter(next);
  };

  const togglePlay = () => {
    const rec = snapshot.record;
    if (!rec || rec.chapters.length <= 1) return;
    if (snapshot.playing) {
      stopTimer();
      emit({ ...snapshot, playing: false });
      return;
    }
    emit({ ...snapshot, playing: true });
    stopTimer();
    playTimer = globalThis.setInterval(() => {
      if (disposed || !snapshot.playing) {
        stopTimer();
        return;
      }
      stepNext();
    }, stepMs);
  };

  const dispose = () => {
    disposed = true;
    lifecycleEpoch += 1;
    stopTimer();
    for (const url of frameUrls.values()) {
      revokeUrl(url);
    }
    frameUrls.clear();
    inflightFrames.clear();
  };

  return {
    subscribe: (listener) => {
      disposed = false;
      listeners.add(listener);
      loadList();
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          dispose();
        }
      };
    },
    getSnapshot: () => snapshot,
    selectChapter,
    stepPrev,
    stepNext,
    togglePlay,
    dispose,
  };
}
