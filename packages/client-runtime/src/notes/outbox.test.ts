import { expect, it } from "@effect/vitest";
import { NoteDocument } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import { NoteOutboxRow } from "./outbox.ts";

const decodeRow = Schema.decodeUnknownSync(NoteOutboxRow);
const revision = "a".repeat(64);
const current = Schema.decodeUnknownSync(NoteDocument)({
  path: "note.md",
  folder: null,
  title: "Note",
  body: "hub",
  status: "doing",
  threads: [],
  updatedBy: "agent",
  revision: "b".repeat(64),
  updatedAt: "2026-10-19T00:00:00.000Z",
  size: 3,
});

it("loads a stored conflict whose title predates the wire title cap", () => {
  const stored = {
    environmentId: "hub",
    path: "note.md",
    body: "mine",
    baseRevision: revision,
    localUpdatedAt: 1,
    state: "conflict",
    current: { ...current, title: "t".repeat(300) },
    inFlight: null,
  };
  expect(decodeRow(stored).current?.title).toHaveLength(300);
});

it("loads drafts saved under paths that predate the folder length limit", () => {
  const legacy = {
    environmentId: "hub",
    path: `${"f".repeat(121)}/a.md`,
    body: "mine",
    baseRevision: null,
    localUpdatedAt: 1,
    state: "pending",
    current: null,
    inFlight: null,
  };
  expect(decodeRow(legacy).path).toBe(legacy.path);
});
