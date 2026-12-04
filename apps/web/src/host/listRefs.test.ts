import { describe, expect, it } from "vitest";
import type { VcsRef } from "@goat2/contracts-rs";
import { client_frame__list_refs, client_frame__list_refs_remote, host_frame__command_result_list_refs } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { FakeHost } from "./fakeHost.ts";
import { HostClient } from "./client.ts";
import { memoryStorage } from "./outbox.ts";
import { demoWorld } from "./demoWorld.ts";

const tick = (ms = 0) => new Promise((r) => setTimeout(r, ms));
const ref = (name: string, o: Partial<VcsRef> = {}): VcsRef => ({ name, current: false, isDefault: false, isRemote: false, worktreePath: null, ...o });
// Newest first, as goat2-host's snapshot orders them.
const REPO = "/work/repo";
// A repository with a remote but nothing fetched yet: still hasPrimaryRemote, like the real host.
const LONELY = "/work/unfetched";
const refs: VcsRef[] = [
  ref("topic"),
  ref("main", { current: true, isDefault: true, upstreamRef: "refs/remotes/origin/main", worktreePath: REPO }),
  ref("origin/feature", { isRemote: true, remoteName: "origin" }),
  ref("origin/main", { isRemote: true, remoteName: "origin", isDefault: true }),
  ref("origin/dev", { isRemote: true, remoteName: "origin" }),
];
const setup = async () => {
  const fake = new FakeHost({ ...demoWorld(), refs: { [REPO]: { refs, hasPrimaryRemote: true }, [LONELY]: { refs: [ref("main", { current: true })], hasPrimaryRemote: true } } }, { connect: "open" });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  await tick(5);
  return { fake, client };
};
const names = (answer: Awaited<ReturnType<HostClient["listRefs"]>>) => (answer.ok ? answer.value.refs.map((r) => r.name) : answer.error.reason);

describe("HostClient.listRefs (list_refs)", () => {
  it("sends one list_refs frame and returns the host's VcsListRefsResult", async () => {
    const { client, fake } = await setup();
    const answer = await client.listRefs({ cwd: REPO, limit: 2, refKind: "all" });
    const sent = fake.received.filter((f) => (f as { type?: string }).type === "list_refs");
    expect(sent).toEqual([expect.objectContaining({ type: "list_refs", cwd: REPO, limit: 2, refKind: "all", reqId: expect.any(String), clientRequestId: expect.any(String) })]);
    // Current, then default, then newest; origin/main hides behind local main.
    expect(answer).toEqual({ ok: true, value: { isAtRepositoryRoot: true, refs: [refs[1], refs[0]], isRepo: true, hasPrimaryRemote: true, nextCursor: 2, totalCount: 4 } });
    const next = await client.listRefs({ cwd: REPO, limit: 2, cursor: 2 });
    expect(names(next)).toEqual(["origin/feature", "origin/dev"]);
    expect(next.ok && next.value.nextCursor).toBeNull();
  });
  it("filters by kind and query, and keeps matching origin refs on request", async () => {
    const { client } = await setup();
    expect(names(await client.listRefs({ cwd: REPO, refKind: "local" }))).toEqual(["main", "topic"]);
    expect(names(await client.listRefs({ cwd: REPO, refKind: "remote" }))).toEqual(["origin/feature", "origin/dev"]);
    expect(names(await client.listRefs({ cwd: REPO, query: "DE" }))).toEqual(["origin/dev"]);
    expect(names(await client.listRefs({ cwd: REPO, includeMatchingRemoteRefs: true }))).toEqual(["main", "origin/main", "topic", "origin/feature", "origin/dev"]);
  });
  it("answers isRepo false outside a repository and refuses a relative folder", async () => {
    const { client } = await setup();
    expect(await client.listRefs({ cwd: LONELY })).toMatchObject({ ok: true, value: { isRepo: true, hasPrimaryRemote: true, totalCount: 1 } });
    expect(await client.listRefs({ cwd: "/work/plain" })).toEqual({ ok: true, value: { refs: [], isRepo: false, hasPrimaryRemote: false, nextCursor: null, totalCount: 0 } });
    expect(await client.listRefs({ cwd: "work/repo" })).toMatchObject({ ok: false, error: { code: "invalid_request", reason: "invalid_request" } });
  });
  it("is a read: a reused request id with other arguments is answered afresh", async () => {
    const { client } = await setup();
    const first = await client.command({ type: "list_refs", cwd: REPO, limit: 1 }, "same-id");
    const second = await client.command({ type: "list_refs", cwd: REPO, refKind: "remote" }, "same-id");
    expect(first.ok && first.value?.listRefs?.refs.map((r) => r.name)).toEqual(["main"]);
    expect(second.ok && second.value?.listRefs?.refs.map((r) => r.name)).toEqual(["origin/feature", "origin/dev"]);
    expect(second.value?.deduped).toBeUndefined();
  });
  it("matches the contract fixtures (wire shape checked against goat2-contracts)", async () => {
    const { reqId: _r, clientRequestId: _c, type: _t, ...input } = client_frame__list_refs;
    const { client } = await setup();
    // The fixture asks for "dev" from cursor 100: one match in this repository, the page past it is empty.
    expect(await client.listRefs(input)).toMatchObject({ ok: true, value: { refs: [], nextCursor: null, totalCount: 1 } });
    expect(host_frame__command_result_list_refs.value.listRefs.refs.map((r) => r.name)).toEqual(["feature", "main", "origin/dev"]);
  });
  it("forwards machine on remote list_refs and isolates peer refs from local refs at the same path", async () => {
    const remoteRepo = "/remote/repo";
    const remoteRefs: VcsRef[] = [
      ref("feature/peer", { current: true }),
      ref("main", { isDefault: true }),
      ref("origin/release", { isRemote: true, remoteName: "origin" }),
    ];
    const fake = new FakeHost(
      {
        ...demoWorld(),
        refs: { [remoteRepo]: { refs: [ref("local-only", { current: true, isDefault: true })], hasPrimaryRemote: false } },
        remoteRefs: { "studio-1": { [remoteRepo]: { refs: remoteRefs, hasPrimaryRemote: true } } },
      },
      { connect: "open" },
    );
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    await tick(5);
    const remote = await client.listRefs({ cwd: remoteRepo, machine: { nodeId: "studio-1", name: "Mac Studio" } });
    expect(names(remote)).toEqual(["feature/peer", "main", "origin/release"]);
    const sent = fake.received.filter((f) => (f as { type?: string }).type === "list_refs");
    expect(sent).toEqual([
      expect.objectContaining({
        type: "list_refs",
        cwd: remoteRepo,
        machine: { nodeId: "studio-1", name: "Mac Studio" },
      }),
    ]);
    // Local list_refs at the same cwd reads local refs without machine.
    expect(names(await client.listRefs({ cwd: remoteRepo }))).toEqual(["local-only"]);
    // Contract fixture for remote list_refs matches client.listRefs input.
    const { reqId: _r, clientRequestId: _c, type: _t, ...fixtureInput } = client_frame__list_refs_remote;
    expect(await client.listRefs(fixtureInput)).toMatchObject({ ok: true, value: { isRepo: false, refs: [] } });
  });
  it("reports a host without a connection like every command", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "never" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    expect(await client.listRefs({ cwd: REPO })).toMatchObject({ ok: false, error: { reason: "not_connected" } });
  });
});

