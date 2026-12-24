// Lazy-loaded compact 3-use chaptered proof playback card (Browser / Desktop / Phone).
// Kept outside `apps/web/src/components/` (ratchet compliance) and lazy-imported from
// ScreenRunMetaStrip so first-frame JS bundle stays < 2,960,000 B gzip.
// Registers its own lazy English strings (`../i18n/groups/proofTimeline.ts`).
import "../i18n/groups/proofTimeline.ts";
import { useState, useSyncExternalStore } from "react";
import { SurfaceUseIcon } from "../components/icons/SurfaceUseIcons.tsx";
import { localizeDurationText } from "../durationText.ts";
import { useWebLocale, useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { screenActionLabel, screenSubjectLabel } from "./screenCellRow.ts";
import {
  createProofTimelineController,
  type ProofChapterOutcome,
  type ProofSurface,
  type ProofTimelineFetchDeps,
  type ProofTimelineRecord,
} from "./proofTimelineStore.ts";

function formatMs(ms: number): string {
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const seconds = ms / 1000;
  return `${seconds.toFixed(seconds < 10 ? 1 : 0)}s`;
}

function surfaceLabelKey(surface: ProofSurface): WebTranslationKey {
  switch (surface) {
    case "browser":
      return "proofTimeline.surface.browser";
    case "phone":
      return "proofTimeline.surface.phone";
    case "desktop":
      return "proofTimeline.surface.desktop";
  }
}

function outcomeLabelKey(outcome: ProofChapterOutcome): WebTranslationKey {
  switch (outcome) {
    case "confirmed":
      return "proofTimeline.outcome.confirmed";
    case "refused":
      return "proofTimeline.outcome.refused";
    case "partial":
      return "proofTimeline.outcome.partial";
    case "unknown_outcome":
      return "proofTimeline.outcome.unknownOutcome";
    case "unverifiable":
      return "proofTimeline.outcome.unverifiable";
  }
}

function toSurfaceIconKind(surface: ProofSurface): "browser" | "computer" | "phone" {
  return surface === "desktop" ? "computer" : surface;
}

export interface ProofTimelineCardProps {
  readonly threadId: string;
  readonly cellId: string;
  /** Optional pre-seeded proof record (tests and inline previews). */
  readonly initialRecord?: ProofTimelineRecord | null | undefined;
  /** Optional dependency overrides for isolated unit tests. */
  readonly fetchDeps?: ProofTimelineFetchDeps | undefined;
  /** True when the thread runs on a remote peer machine (local proof store has no remote data). */
  readonly isRemoteThread?: boolean | undefined;
}

export function ProofTimelineCard({
  threadId,
  cellId,
  initialRecord,
  fetchDeps,
  isRemoteThread = false,
}: ProofTimelineCardProps) {
  const t = useWebT();
  const locale = useWebLocale();
  const [controllerState] = useState(() => ({
    key: `${threadId}\0${cellId}`,
    controller: createProofTimelineController(threadId, cellId, initialRecord, fetchDeps),
  }));

  const snapshot = useSyncExternalStore(
    controllerState.controller.subscribe,
    controllerState.controller.getSnapshot,
    controllerState.controller.getSnapshot,
  );

  if (isRemoteThread) {
    return null;
  }

  if (snapshot.status === "idle" || snapshot.status === "loading") {
    return (
      <div
        data-proof-timeline-card=""
        data-proof-timeline-state="loading"
        style={{
          backgroundColor: "var(--surface-code-well)",
          border: "1px solid var(--border-subtle)",
          borderRadius: "var(--radius-control)",
          padding: "8px 10px",
          fontSize: 12,
          color: "var(--fg-muted)",
        }}
      >
        {t("proofTimeline.loading")}
      </div>
    );
  }

  if (snapshot.status === "empty" || snapshot.status === "error" || !snapshot.record) {
    return (
      <div
        data-proof-timeline-card=""
        data-proof-timeline-state={snapshot.status}
        style={{
          backgroundColor: "var(--surface-code-well)",
          border: "1px solid var(--border-subtle)",
          borderRadius: "var(--radius-control)",
          padding: "8px 10px",
          fontSize: 12,
          color: "var(--fg-muted)",
        }}
      >
        {snapshot.status === "error"
          ? t("proofTimeline.loadFailed")
          : t("proofTimeline.sessionScopedEmpty")}
      </div>
    );
  }

  const record = snapshot.record;
  const chapters = record.chapters;
  const active = chapters[snapshot.activeIndex] ?? chapters[0];
  if (!active) return null;

  const canStep = chapters.length > 1;

  return (
    <section
      aria-label={t("proofTimeline.ariaLabel")}
      data-proof-timeline-card=""
      data-proof-id={record.proofId}
      style={{
        backgroundColor: "var(--surface-code-well)",
        border: "1px solid var(--border-subtle)",
        borderRadius: "var(--radius-control)",
        padding: "10px 12px",
        display: "flex",
        flexDirection: "column",
        gap: 8,
        minWidth: 0,
      }}
    >
      {/* Header: 3-use surface icons, chapter count, total duration, playback controls */}
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 8,
          flexWrap: "wrap",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
          <span
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 4,
              color: "var(--fg-primary)",
              fontSize: 12,
              fontWeight: 600,
            }}
          >
            <SurfaceUseIcon
              surface={toSurfaceIconKind(active.surface)}
              aria-hidden="true"
              className="block size-3.5 shrink-0"
            />
            {t("proofTimeline.heading")}
          </span>
          <span
            data-proof-chapter-counter=""
            style={{
              fontSize: 12,
              color: "var(--fg-muted)",
              fontVariantNumeric: "tabular-nums",
            }}
          >
            {t("proofTimeline.chapterProgress", {
              current: snapshot.activeIndex + 1,
              total: chapters.length,
            })}
          </span>
          <span
            style={{
              fontSize: 12,
              color: "var(--fg-faint)",
              fontVariantNumeric: "tabular-nums",
            }}
          >
            {localizeDurationText(formatMs(record.totalDurationMs), locale)}
          </span>
        </div>

        {canStep ? (
          <div style={{ display: "inline-flex", alignItems: "center", gap: 4 }}>
            <button
              type="button"
              data-proof-prev=""
              aria-label={t("proofTimeline.prevChapter")}
              onClick={controllerState.controller.stepPrev}
              style={{
                backgroundColor: "var(--surface-well)",
                border: "1px solid var(--border-bevel-inner)",
                borderRadius: "var(--radius-mark)",
                color: "var(--fg-primary)",
                cursor: "pointer",
                fontSize: 12,
                fontWeight: 500,
                padding: "2px 8px",
              }}
            >
              {t("proofTimeline.prevShort")}
            </button>
            <button
              type="button"
              data-proof-play=""
              aria-pressed={snapshot.playing}
              onClick={controllerState.controller.togglePlay}
              style={{
                backgroundColor: snapshot.playing ? "var(--fg-primary)" : "var(--surface-well)",
                border: "1px solid var(--border-bevel-inner)",
                borderRadius: "var(--radius-mark)",
                color: snapshot.playing ? "var(--fg-on-primary)" : "var(--fg-primary)",
                cursor: "pointer",
                fontSize: 12,
                fontWeight: 500,
                padding: "2px 9px",
              }}
            >
              {snapshot.playing ? t("proofTimeline.pause") : t("proofTimeline.play")}
            </button>
            <button
              type="button"
              data-proof-next=""
              aria-label={t("proofTimeline.nextChapter")}
              onClick={controllerState.controller.stepNext}
              style={{
                backgroundColor: "var(--surface-well)",
                border: "1px solid var(--border-bevel-inner)",
                borderRadius: "var(--radius-mark)",
                color: "var(--fg-primary)",
                cursor: "pointer",
                fontSize: 12,
                fontWeight: 500,
                padding: "2px 8px",
              }}
            >
              {t("proofTimeline.nextShort")}
            </button>
          </div>
        ) : null}
      </div>

      {/* Scrubbable chapter strip */}
      <div
        role="tablist"
        aria-label={t("proofTimeline.chaptersAria")}
        style={{
          display: "flex",
          alignItems: "center",
          gap: 4,
          overflowX: "auto",
          paddingBottom: 2,
        }}
      >
        {chapters.map((chapter, idx) => {
          const selected = idx === snapshot.activeIndex;
          return (
            <button
              key={chapter.chapterId}
              type="button"
              role="tab"
              aria-selected={selected}
              data-proof-chapter-tab={idx}
              onClick={() => controllerState.controller.selectChapter(idx)}
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 5,
                flexShrink: 0,
                backgroundColor: selected ? "var(--surface-well)" : "transparent",
                border: selected
                  ? "1px solid var(--border-bevel-inner)"
                  : "1px solid transparent",
                borderRadius: "calc(var(--radius-mark) + 1px)",
                color: selected ? "var(--fg-primary)" : "var(--fg-muted)",
                cursor: "pointer",
                fontSize: 12,
                fontWeight: selected ? 600 : 400,
                padding: "3px 8px",
              }}
            >
              <SurfaceUseIcon
                surface={toSurfaceIconKind(chapter.surface)}
                aria-hidden="true"
                className="block size-3 shrink-0"
              />
              <span>{screenActionLabel(chapter.verb, locale)}</span>
            </button>
          );
        })}
      </div>

      {/* Active chapter detail & optional proof frame */}
      <div
        data-proof-active-chapter={active.chapterId}
        style={{
          display: "flex",
          flexDirection: "column",
          gap: 6,
          borderTop: "1px solid var(--border-subtle)",
          paddingTop: 8,
        }}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            flexWrap: "wrap",
            gap: 8,
            fontSize: 12,
            color: "var(--fg-secondary)",
            fontVariantNumeric: "tabular-nums",
          }}
        >
          <span style={{ fontWeight: 500, color: "var(--fg-primary)" }}>
            {t(surfaceLabelKey(active.surface))}
          </span>
          <span>{screenActionLabel(active.verb, locale)}</span>
          {active.targetLabel ? (
            <span style={{ color: "var(--fg-muted)" }}>{screenSubjectLabel(active.targetLabel, locale)}</span>
          ) : null}
          <span
            data-proof-outcome={active.outcome}
            style={{
              border: "1px solid var(--border-subtle)",
              borderRadius: 999,
              padding: "1px 7px",
              fontSize: 12,
              color:
                active.outcome === "refused"
                  ? "var(--signal-danger-text)"
                  : "var(--fg-muted)",
            }}
          >
            {t(outcomeLabelKey(active.outcome))}
          </span>
          <span style={{ color: "var(--fg-faint)" }}>{localizeDurationText(formatMs(active.durationMs), locale)}</span>
          {active.errorCode ? (
            <span style={{ fontFamily: "var(--font-mono)", color: "var(--signal-danger-text)" }}>
              {active.errorCode}
            </span>
          ) : null}
        </div>

        {snapshot.frameUrl ? (
          <img
            data-proof-frame-img=""
            src={snapshot.frameUrl}
            alt={t("proofTimeline.frameAlt", {
              index: snapshot.activeIndex + 1,
              verb: screenActionLabel(active.verb, locale),
            })}
            style={{
              maxHeight: 200,
              width: "100%",
              objectFit: "contain",
              borderRadius: "calc(var(--radius-control) - 2px)",
              border: "1px solid var(--border-subtle)",
              backgroundColor: "var(--surface-well)",
            }}
          />
        ) : snapshot.frameLoading ? (
          <div style={{ fontSize: 12, color: "var(--fg-muted)" }}>
            {t("proofTimeline.loadingFrame")}
          </div>
        ) : (
          <div data-proof-no-frame="" style={{ fontSize: 12, color: "var(--fg-faint)" }}>
            {t("proofTimeline.noFrameAttached")}
          </div>
        )}
      </div>
    </section>
  );
}

export default ProofTimelineCard;
