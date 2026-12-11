import { describe, expect, it } from "vitest";
import { FakeArtifacts } from "./fakeArtifacts.ts";

describe("fake artifact lifecycle", () => {
  it("rejects control characters in renamed titles", async () => {
    const store = new FakeArtifacts(() => {}, () => 10);
    store.seed({ machine: null, artifactId: "a", title: "A", kind: "markdown", texts: ["one"], createdAtMs: 1 });
    expect(await store.command({ type: "artifact_rename", artifactId: "a", title: "A\u0085B" }, "")).toMatchObject({ ok: false, reason: "invalid_title" });
  });
  it("updates metadata and text, rejects stale writes, and broadcasts deletion", async () => {
    const events: unknown[] = [];
    const store = new FakeArtifacts((frame) => events.push(frame), () => 10);
    store.seed({ machine: null, artifactId: "a", title: "Old", kind: "markdown", texts: ["one"], createdAtMs: 1 });
    store.subscribe("s", null);
    const send = (type: string, fields: Record<string, unknown>) => store.command({ type, artifactId: "a", ...fields }, "");
    expect(await send("artifact_rename", { title: " New " })).toMatchObject({ ok: true, value: { artifactDetail: { artifact: { title: "New" } } } });
    expect(await send("artifact_set_starred", { starred: true })).toMatchObject({ ok: true, value: { artifactDetail: { artifact: { starred: true } } } });
    expect(await send("artifact_update", { expectedVersion: 0, text: "wrong" })).toMatchObject({ ok: false, reason: "version_conflict" });
    expect(await send("artifact_update", { expectedVersion: 1, text: "two", clientRequestId: "update" })).toMatchObject({ ok: true, value: { artifactWrite: { version: { version: 2 } } } });
    expect(await send("artifact_delete", { expectedVersion: 1, clientRequestId: "delete" })).toMatchObject({ ok: false, reason: "version_conflict" });
    expect(await send("artifact_delete", { expectedVersion: 2, clientRequestId: "delete" })).toMatchObject({ ok: true, value: { artifactDeleted: { replayed: false } } });
    expect(events).toContainEqual(expect.objectContaining({ type: "artifact_updated", deleted: true }));
    expect(await send("artifact_get", {})).toMatchObject({ ok: false, reason: "not_found" });
  });

  it("requires overwrite for an existing workspace path", async () => {
    const store = new FakeArtifacts(() => {}, () => 10);
    store.seed({ machine: null, artifactId: "a", title: "A", kind: "markdown", texts: ["hello"], createdAtMs: 1 });
    const send = (overwrite = false) => store.command({ type: "artifact_save_to_workspace", artifactId: "a", threadId: "t", path: "a.md", overwrite }, "");
    expect(await send()).toMatchObject({ ok: true, value: { artifactSaved: { bytes: 5, overwritten: false } } });
    expect(await send()).toMatchObject({ ok: false, reason: "file_exists" });
    expect(await send(true)).toMatchObject({ ok: true, value: { artifactSaved: { overwritten: true } } });
  });
});
