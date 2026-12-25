// The demo host's artifact library (docs/design/artifacts-library.md): artifact_query, artifact_facets and
// artifact_previews over the records of one machine's in-memory store (fakeArtifacts.ts), by the shared client rules.
import type { ArtifactRecord } from "@goat2/contracts-rs";
import { browseArtifacts, libraryFilterKey, type ArtifactLibraryFilter, type ArtifactLibrarySort, type ArtifactLibraryView } from "./artifacts.ts";
import type { FakeArtifactAnswer } from "./fakeArtifacts.ts";

type Frame = Readonly<Record<string, unknown>>;

const PREVIEW_CHARS = 600;

/** A version's text with its artifact; artifactId, where it is known, saves the search for it. */
type LatestText = (versionId: string, artifactId?: string) => { readonly record: ArtifactRecord; readonly text: string } | null;

function filterOf(frame: Frame): ArtifactLibraryFilter {
  const text = (key: string) => (typeof frame[key] === "string" ? { [key]: frame[key] } : {});
  return { view: (typeof frame.view === "string" ? frame.view : "all") as ArtifactLibraryView, ...text("query"), ...(frame.in === "content" ? { in: "content" as const } : {}), ...text("kind"), ...text("purpose"), ...text("projectId"), ...text("threadId") };
}

function readable(kind: string, text: string): string {
  if (kind !== "html") return text;
  return text.replace(/<(style|script|head)[\s\S]*?<\/\1>/gi, " ").replace(/<[^>]+>/g, " ").replace(/\s+/g, " ").trim();
}

/** A content search as the host does it: every word starts a word of the latest version's text. */
function holdsWords(query: string, latestText: LatestText): (record: ArtifactRecord) => boolean {
  const split = (text: string) => text.normalize("NFKC").toLowerCase().split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  const wanted = split(query);
  return (record) => {
    const words = split(readable(record.kind, latestText(record.latestVersionId, record.artifactId)?.text ?? ""));
    return wanted.length > 0 && wanted.every((word) => words.some((one) => one.startsWith(word)));
  };
}

/** The answer to a library read; null when the frame is not one. */
export function fakeLibraryRead(frame: Frame, records: readonly ArtifactRecord[], revision: number, latestText: LatestText): FakeArtifactAnswer | null {
  if (frame.type === "artifact_previews") {
    const previews = (Array.isArray(frame.versionIds) ? frame.versionIds : []).flatMap((versionId: string) => {
      const found = latestText(versionId);
      if (!found) return [];
      const text = readable(found.record.kind, found.text);
      return [{ artifactId: found.record.artifactId, versionId, text: text.slice(0, PREVIEW_CHARS), truncated: text.length > PREVIEW_CHARS }];
    });
    return { ok: true, value: { artifactPreviews: { previews } } };
  }
  if (frame.type !== "artifact_query" && frame.type !== "artifact_facets") return null;
  const filter = filterOf(frame);
  const sort = (typeof frame.sort === "string" ? frame.sort : "updated") as ArtifactLibrarySort;
  const { artifacts, facets } = filter.in === "content" && filter.query
    ? browseArtifacts(records.filter(holdsWords(filter.query, latestText)), { ...filter, query: "" }, sort)
    : browseArtifacts(records, filter, sort);
  if (frame.type === "artifact_facets") return { ok: true, value: { artifactFacets: { ...facets, revision } } };
  const key = sort + libraryFilterKey(filter);
  let start = 0;
  if (typeof frame.cursor === "string") {
    const [asked, after] = JSON.parse(frame.cursor) as [string, string];
    if (asked !== key) return { ok: false, code: "invalid_request", reason: "invalid_request", message: "The cursor belongs to another filter or sort." };
    start = artifacts.findIndex((artifact) => artifact.artifactId === after) + 1;
  }
  const items = artifacts.slice(start, start + (typeof frame.limit === "number" ? frame.limit : 40));
  const last = items.at(-1);
  return { ok: true, value: { artifactQuery: { items, revision, ...(last && start + items.length < artifacts.length ? { nextCursor: JSON.stringify([key, last.artifactId]) } : {}) } } };
}

/** The record after artifact_set_archived, artifact_set_purpose or artifact_mark_opened; null for another frame. */
export function fakeLibraryChange(frame: Frame, record: ArtifactRecord, nowMs: number): ArtifactRecord | null {
  if (frame.type === "artifact_mark_opened") return { ...record, lastOpenedAtMs: nowMs };
  if (frame.type === "artifact_set_purpose") {
    return typeof frame.purpose === "string" ? { ...record, purpose: frame.purpose, purposeSource: "person" } : { ...record, purpose: "other", purposeSource: "rule" };
  }
  if (frame.type !== "artifact_set_archived") return null;
  const { archivedAtMs, ...active } = record;
  return frame.archived === true ? { ...record, archivedAtMs: archivedAtMs ?? nowMs } : active;
}
