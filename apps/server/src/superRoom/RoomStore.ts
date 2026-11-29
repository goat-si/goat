import {
  ModelSelection,
  ProjectId,
  ThreadId,
  roomMentionTokens,
  resolveRoomMention,
  type RoomProvider,
  SuperRoomError,
  type RoomMessage,
  type SuperRoomChange,
  type SuperRoomView,
} from "@goat/contracts";
import { randomUuidV4 } from "@goat/shared/randomUuid";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";
import { roomPrompt } from "./roomProtocol.ts";

interface Header {
  enabled: number;
  handoff_limit: number;
  generation: number;
}
interface Member {
  handle: string;
  thread: string;
  model: string;
  cursor: number;
}
export interface RoomWork {
  project: ProjectId;
  seq: number;
  root: number;
  generation: number;
  handle: string;
  attempt: number;
  run: string | null;
  thread: ThreadId;
  model: string;
  cursor: number;
  sender: string | null;
  prompt: string | null;
}
const decodeModel = Schema.decodeEffect(Schema.fromJsonString(ModelSelection));
const encodeModel = Schema.encodeEffect(Schema.fromJsonString(ModelSelection));
const refused = (message: string) => new SuperRoomError({ message });

export const makeRoomStore = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const header = (p: ProjectId) =>
    sql<Header>`SELECT enabled,handoff_limit,generation FROM super_rooms WHERE project=${p}`;
  const members = (p: ProjectId) =>
    sql<Member>`SELECT handle,thread,model,cursor FROM super_room_members WHERE project=${p} ORDER BY rowid`;
  const read = Effect.fn("SuperRoom.read")(function* (p: ProjectId, before?: number) {
    const [room] = yield* header(p);
    if (!room) return null;
    const roster = yield* members(p);
    const messages = yield* sql<RoomMessage>`
        SELECT seq,author,body AS text,posted_at AS postedAt,activity_at AS activityAt
        FROM super_room_messages
        WHERE project=${p} AND seq<${before ?? Number.MAX_SAFE_INTEGER}
        ORDER BY seq DESC LIMIT 50
      `;
    const deliveries = messages.length
      ? yield* sql<Omit<SuperRoomView["deliveries"][number], "retryable"> & { generation: number }>`
          SELECT d.seq,d.handle,d.state,d.detail,d.tokens,d.generation
          FROM super_room_deliveries d
          JOIN super_room_messages m ON m.seq=d.seq
          WHERE m.project=${p} AND d.seq BETWEEN ${messages.at(-1)?.seq ?? 0} AND ${messages[0]?.seq ?? 0}
          ORDER BY d.seq,d.handle
        `
      : [];
    return {
      enabled: !!room.enabled,
      limit: room.handoff_limit,
      members: yield* Effect.forEach(roster, (m) =>
        Effect.map(decodeModel(m.model), (modelSelection) => ({
          handle: m.handle,
          threadId: ThreadId.make(m.thread),
          modelSelection,
        })),
      ),
      messages: [...messages].reverse(),
      deliveries: deliveries.map(({ generation, ...d }) => ({
        ...d,
        retryable:
          Boolean(room.enabled) &&
          d.state === "failed" &&
          generation === room.generation &&
          roster.some((m) => m.handle === d.handle && m.cursor <= d.seq),
      })),
    } satisfies Omit<SuperRoomView, "providers">;
  });
  const join = Effect.fn("SuperRoom.join")(function* (p: ProjectId, provider: RoomProvider) {
    const handle = provider.handle;
    const model = yield* encodeModel(provider.modelSelection);
    const [existing] = yield* sql<{
      model: string;
    }>`SELECT model FROM super_room_members WHERE project=${p} AND handle=${handle}`;
    if (existing) {
      if ((yield* decodeModel(existing.model)).instanceId !== provider.modelSelection.instanceId)
        return yield* refused("This address belongs to a different provider in the existing room.");
      if (existing.model !== model)
        yield* sql`UPDATE super_room_members SET model=${model} WHERE project=${p} AND handle=${handle}`;
      return;
    }
    const thread = "room-" + (yield* randomUuidV4);
    yield* sql`INSERT INTO super_room_members(project,handle,thread,model)
      VALUES (${p},${handle},${thread},${model})`;
  });
  const change = Effect.fn("SuperRoom.change")(function* (
    p: ProjectId,
    input: SuperRoomChange,
    providers: readonly RoomProvider[],
  ) {
    if (input.kind !== "retry")
      yield* sql`INSERT INTO super_rooms(project,enabled,handoff_limit) VALUES (${p},1,2) ON CONFLICT(project) DO NOTHING`;
    const [room] = yield* header(p);
    if (!room) return yield* refused("No room delivery to retry.");
    if (input.kind === "settings") {
      yield* sql`
        UPDATE super_rooms
        SET enabled=${Number(input.enabled)},handoff_limit=${input.limit},generation=generation+${Number(!!room.enabled && !input.enabled)}
        WHERE project=${p}
      `;
      if (!input.enabled)
        yield* sql`
          UPDATE super_room_deliveries
          SET state='stopped',prompt=NULL
          WHERE state='queued'
          AND seq IN (SELECT seq
          FROM super_room_messages
          WHERE project=${p})
        `;
      return;
    }
    if (input.kind === "retry") {
      if (!room.enabled) return yield* refused("Resume Super mode first.");
      const updated = yield* sql`
          UPDATE super_room_deliveries
          SET state='queued', run=NULL, detail=NULL, attempt=attempt+CASE WHEN run IS NULL THEN 0 ELSE 1 END
          WHERE seq=${input.seq} AND handle=${input.handle} AND generation=${room.generation} AND state='failed'
          AND seq IN (SELECT seq
          FROM super_room_messages
          WHERE project=${p})
          AND NOT EXISTS (SELECT 1
          FROM super_room_members
          WHERE project=${p} AND handle=${input.handle} AND cursor>${input.seq})
          RETURNING seq
        `;
      if (!updated.length)
        return yield* refused("This delivery is no longer retryable. Send a new mention.");
      const provider = providers.find((entry) => entry.handle === input.handle);
      if (!provider) return yield* refused("This provider is no longer available in the project.");
      yield* join(p, provider);
      return;
    }
    const request = "person:" + input.requestId;
    const [existing] = yield* sql<{
      body: string;
    }>`SELECT body FROM super_room_messages WHERE project=${p} AND request=${request}`;
    if (existing) {
      if (existing.body !== input.text) return yield* refused("This message ID was already used.");
      return;
    }
    if (!room.enabled) return yield* refused("Resume Super mode first.");
    const [message] = yield* sql<{
      seq: number;
    }>`INSERT INTO super_room_messages(project,request,body,posted_at) VALUES(${p},${request},${input.text},strftime('%Y-%m-%dT%H:%M:%fZ','now')) RETURNING seq`;
    if (!message) return yield* refused("Could not store the message.");
    const handles = providers.map((provider) => provider.handle);
    const targets = new Set<RoomProvider>();
    for (const token of roomMentionTokens(input.text)) {
      const handle = resolveRoomMention(token, handles);
      const provider = providers.find((entry) => entry.handle === handle);
      if (!provider)
        return yield* refused(
          "Unknown or unavailable provider @" +
            token +
            ". Choose an address from the room suggestions.",
        );
      targets.add(provider);
    }
    for (const target of targets) {
      yield* join(p, target);
      const h = target.handle;
      yield* sql`
        INSERT INTO super_room_deliveries(seq,handle,root,generation,state)
        VALUES (${message.seq},${h},${message.seq},${room.generation},'queued')
      `;
    }
  });
  const pending = sql<RoomWork>`SELECT m.project,d.seq,d.handle,d.root,d.generation,d.attempt,d.run,d.prompt,r.thread,r.model,r.cursor,s.thread AS sender
    FROM super_room_deliveries d JOIN super_room_messages m USING(seq)
    JOIN super_room_members r ON r.project=m.project AND r.handle=d.handle
    LEFT JOIN super_room_members s ON s.project=m.project AND s.handle=m.author
    WHERE d.state IN ('queued','running') AND NOT EXISTS (
      SELECT 1 FROM super_room_deliveries prev JOIN super_room_messages pm ON pm.seq=prev.seq
      WHERE prev.handle=d.handle AND prev.state IN ('queued','running') AND pm.project=m.project AND prev.seq<d.seq)
    ORDER BY d.checked,d.seq,d.handle LIMIT 16`;
  const prepare = Effect.fn("SuperRoom.prepare")(function* (
    job: RoomWork,
    roster: readonly string[],
  ) {
    if (job.prompt) return job.prompt;
    const messages = yield* sql<RoomMessage>`
        SELECT seq,author,body AS text
        FROM super_room_messages
        WHERE project=${job.project} AND seq>${Math.min(job.cursor, job.seq - 1)} AND seq<=${job.seq}
        ORDER BY seq DESC LIMIT 101
      `;
    const invited = (yield* members(job.project))
      .map((m) => m.handle)
      .filter((handle) => roster.includes(handle));
    const prompt = roomPrompt(job.handle, invited, messages);
    yield* sql`UPDATE super_room_deliveries SET prompt=${prompt} WHERE seq=${job.seq} AND handle=${job.handle} AND state='queued'`;
    return prompt;
  });
  const allowed = (j: RoomWork) =>
    sql`
      SELECT 1
      FROM super_room_deliveries d
      JOIN super_rooms r ON r.project=${j.project}
      WHERE d.seq=${j.seq} AND d.handle=${j.handle} AND d.state='queued' AND d.attempt=${j.attempt} AND r.enabled=1 AND r.generation=d.generation
    `.pipe(Effect.map((rows) => rows.length === 1));
  const sent = (j: RoomWork, run: string) =>
    sql.withTransaction(
      Effect.gen(function* () {
        yield* sql`
          UPDATE super_room_deliveries
          SET state='running',run=${run}
          WHERE seq=${j.seq} AND handle=${j.handle} AND attempt=${j.attempt} AND state IN ('stopped','queued')
        `;
        yield* sql`UPDATE super_room_members SET cursor=MAX(cursor,${j.seq}) WHERE project=${j.project} AND handle=${j.handle}`;
      }),
    );
  const fail = (j: RoomWork, reason: string) =>
    sql`
      UPDATE super_room_deliveries
      SET state='failed',detail=${reason.slice(0, 400)}
      WHERE seq=${j.seq} AND handle=${j.handle} AND attempt=${j.attempt} AND state IN ('queued','running')
    `;
  const finish = Effect.fn("SuperRoom.finish")(function* (
    j: RoomWork,
    reply: { text: string; targets: readonly string[] },
    tokens: number | null,
    providers: readonly RoomProvider[],
  ) {
    const updated = yield* sql`
        UPDATE super_room_deliveries
        SET state='done',prompt=NULL,tokens=${tokens}
        WHERE seq=${j.seq} AND handle=${j.handle} AND state='running' AND run=${j.run}
        RETURNING seq
      `;
    if (!updated.length) return;
    const [message] = yield* sql<{
      seq: number;
    }>`
      INSERT INTO super_room_messages(project,request,author,body,root,posted_at)
      VALUES(${j.project},${"reply:" + j.seq + ":" + j.handle},${j.handle},${reply.text},${j.root},strftime('%Y-%m-%dT%H:%M:%fZ','now'))
      RETURNING seq
    `;
    const [room] = yield* header(j.project);
    if (!message || !room || !room.enabled || room.generation !== j.generation) return;
    const [used] = yield* sql<{
      n: number;
    }>`SELECT COUNT(*) AS n FROM super_room_deliveries WHERE root=${j.root} AND seq!=root AND state!='limited'`;
    let remaining = room.handoff_limit - (used?.n ?? 0);
    const invited = (yield* members(j.project)).map((m) => m.handle);
    for (const target of reply.targets) {
      const provider = providers.find((entry) => entry.handle === target);
      if (!invited.includes(target) || !provider) continue;
      if (remaining > 0) yield* join(j.project, provider);
      yield* sql`
        INSERT INTO super_room_deliveries(seq,handle,root,generation,state)
        VALUES(${message.seq},${target},${j.root},${room.generation},${remaining-- > 0 ? "queued" : "limited"})
      `;
    }
  });
  const directory = Effect.gen(function* () {
    const rows = yield* sql<{ project: ProjectId; thread: ThreadId | null }>`
      SELECT r.project, m.thread FROM super_rooms r
      LEFT JOIN super_room_members m ON m.project = r.project
      ORDER BY r.rowid DESC, m.rowid`;
    const rooms = new Map<ProjectId, ThreadId[]>();
    for (const row of rows) {
      let members = rooms.get(row.project);
      if (!members) {
        members = [];
        rooms.set(row.project, members);
      }
      if (row.thread !== null) members.push(row.thread);
    }
    return Array.from(rooms, ([projectId, memberThreadIds]) => ({ projectId, memberThreadIds }));
  });
  return {
    directory,
    read: (p: ProjectId, before?: number) => sql.withTransaction(read(p, before)),
    change: (p: ProjectId, c: SuperRoomChange, providers: readonly RoomProvider[]) =>
      sql.withTransaction(change(p, c, providers)),
    pending,
    prepare,
    allowed,
    sent,
    fail,
    finish: (
      j: RoomWork,
      reply: { text: string; targets: readonly string[] },
      tokens: number | null,
      providers: readonly RoomProvider[],
    ) => sql.withTransaction(finish(j, reply, tokens, providers)),
    checked: (j: RoomWork) =>
      sql`UPDATE super_room_deliveries SET checked=unixepoch('subsec') WHERE seq=${j.seq} AND handle=${j.handle}`,
  };
});
