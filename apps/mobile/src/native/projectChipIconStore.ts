import type { ProjectIconColor } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { Atom } from "effect/reactivity";

import type { ProjectIconGlyph } from "../lib/projectIcon";

export interface PendingProjectGlyphTile {
  readonly key: string;
  readonly glyph: ProjectIconGlyph;
  readonly promise: Promise<string>;
  readonly resolve: (uri: string) => void;
  readonly reject: () => void;
}

const MAX_CACHED_PROJECT_GLYPH_TILES = 64;
const PROJECT_GLYPH_IMAGE_IDLE_TTL_MS = 15 * 60_000;

const tiles = new Map<string, PendingProjectGlyphTile>();
let pendingTiles: ReadonlyArray<PendingProjectGlyphTile> = [];
const listeners = new Set<() => void>();

function evictSettledTilesIfNeeded() {
  if (tiles.size < MAX_CACHED_PROJECT_GLYPH_TILES) return;
  const pendingKeys = new Set(pendingTiles.map((tile) => tile.key));
  for (const key of tiles.keys()) {
    if (tiles.size < MAX_CACHED_PROJECT_GLYPH_TILES) break;
    if (!pendingKeys.has(key)) {
      tiles.delete(key);
    }
  }
}

export function projectGlyphKey(glyph: ProjectIconGlyph): string {
  return JSON.stringify(
    glyph.kind === "emoji" ? ["emoji", glyph.emoji] : ["monogram", glyph.text, glyph.color],
  );
}

function decodeGlyphKey(key: string): ProjectIconGlyph {
  const [kind, text, color] = JSON.parse(key) as [string, string, ProjectIconColor];
  return kind === "emoji" ? { kind: "emoji", emoji: text } : { kind: "monogram", text, color };
}

function notify() {
  for (const listener of listeners) listener();
}

function rasterize(key: string): Promise<string> {
  const existing = tiles.get(key);
  if (existing) {
    tiles.delete(key);
    tiles.set(key, existing);
    return existing.promise;
  }
  let resolve!: (uri: string) => void;
  let reject!: () => void;
  const promise = new Promise<string>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  const tile: PendingProjectGlyphTile = {
    key,
    glyph: decodeGlyphKey(key),
    promise,
    resolve,
    reject,
  };
  evictSettledTilesIfNeeded();
  tiles.set(key, tile);
  pendingTiles = [...pendingTiles, tile];
  queueMicrotask(notify);
  return promise;
}

export function finishProjectGlyphTile(tile: PendingProjectGlyphTile, base64: string | undefined) {
  if (base64) {
    tile.resolve(`data:image/png;base64,${base64.replace(/\s/g, "")}`);
  } else {
    if (tiles.get(tile.key) === tile) {
      tiles.delete(tile.key);
    }
    tile.reject();
  }
  pendingTiles = pendingTiles.filter((pending) => pending !== tile);
  notify();
}

export function getPendingProjectGlyphTiles(): ReadonlyArray<PendingProjectGlyphTile> {
  return pendingTiles;
}

export function subscribePendingProjectGlyphTiles(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export const projectGlyphImageAtom = Atom.family((key: string) =>
  Atom.make(Effect.tryPromise(() => rasterize(key))).pipe(
    Atom.setIdleTTL(PROJECT_GLYPH_IMAGE_IDLE_TTL_MS),
    Atom.withLabel(`mobile-project-glyph-image:${key}`),
  ),
);
