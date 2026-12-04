import {
  ModelSelection,
  ProjectId,
  ThreadId,
  roomAudienceTokens,
  roomMemberThreadId,
  roomMentionTokens,
  resolveRoomMention,
  type RoomProvider,
  SuperRoomError,
  type RoomMessage,
  RoomReference,
  type SuperRoomChange,
  type SuperRoomView,
} from "@goat/contracts";
import { randomUuidV4 } from "@goat/shared/randomUuid";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";
import { DEV_REPLAY_INSTANCE_ID } from "../provider/devReplayInstance.ts";
import { roomPrompt } from "./roomProtocol.ts";

interface Header {
  default_handle: string | null;
  enabled: number;
  handoff_limit: number;
  generation: number;
}
interface Member {
  pinned: number;
  handle: string;
  thread: string;
  model: string;
  cursor: number;
}
export interface RoomWork {
  project: ProjectId;
  roomKey: string;
  seq: number;
  root: number;
  generation: number;
  wave: number;
  stopping: number;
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
const encodeTargets = Schema.encodeEffect(Schema.fromJsonString(Schema.Array(Schema.String)));
const encodeModel = Schema.encodeEffect(Schema.fromJsonString(ModelSelection));
const encodeReference = Schema.encodeEffect(Schema.fromJsonString(RoomReference));
const decodeReference = Schema.decodeEffect(Schema.fromJsonString(RoomReference));
const defaultMember = (room: Header, roster: readonly { handle: string }[]) =>
  room.default_handle ??
  roster.find((m) => m.handle === "codex")?.handle ??
  roster[0]?.handle ??
  null;
const refused = (message: string) => new SuperRoomError({ message });

export const makeRoomStore = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const keyFor = (project: ProjectId, roomId?: string) =>
    roomId ? JSON.stringify([project, roomId]) : project;
  const header = (p: string) =>
    sql<Header>`SELECT default_handle,enabled,handoff_limit,generation FROM super_rooms WHERE project=${p}`;
  const members = (p: string) =>
    sql<Member>`SELECT handle,thread,model,cursor,pinned FROM super_room_members WHERE project=${p} AND active=1 ORDER BY rowid`;
  const retryableFailure = sql`d.state='failed' AND d.stopping=0 AND room.enabled=1
    AND d.generation=room.generation AND member.active=1 AND member.cursor<=d.seq`;
  const activeTurn = (p: string) => sql`SELECT 1 FROM super_room_deliveries d
    JOIN super_room_messages m ON m.seq=d.seq
    WHERE m.project=${p} AND d.state IN ('running','queued') LIMIT 1`;
  const moveQueued = Effect.fn(function* (
    p: string,
    request: string,
    target: string,
    after: boolean,
  ) {
    const rows = yield* sql<{
      request: string;
    }>`SELECT request FROM super_room_outbox WHERE project=${p} ORDER BY position,id`;
    const keys = rows.map((row) => row.request);
    if (request === target || !keys.includes(request) || !keys.includes(target)) return;
    keys.splice(keys.indexOf(request), 1);
    keys.splice(keys.indexOf(target) + Number(after), 0, request);
    for (const [position, key] of keys.entries()) {
      yield* sql`UPDATE super_room_outbox SET position=${position} WHERE project=${p} AND request=${key}`;
    }
  });
  const read = Effect.fn("SuperRoom.read")(function* (p: string, before?: number) {
    const [room] = yield* header(p);
    if (!room) return null;
    const roster = yield* members(p);
    const rows = yield* sql<
      Omit<RoomMessage, "reference"> & {
        request: string;
        reference: string | null;
        root: number | null;
        ordinal: number | null;
      }
    >`
        WITH page AS (
        SELECT root,seq,author,body AS text,posted_at AS postedAt,activity_at AS activityAt,request,reference
        FROM super_room_messages
        WHERE project=${p} AND seq<${before ?? Number.MAX_SAFE_INTEGER}
        ORDER BY seq DESC LIMIT 50
        ), questions AS (
          SELECT seq, ROW_NUMBER() OVER (ORDER BY seq) AS ordinal
          FROM super_room_messages WHERE project=${p} AND author IS NULL
          AND seq <= (SELECT MAX(root) FROM page)
        )
        SELECT page.*, questions.ordinal,json_extract(t.payload_json,'$.worktreePath') AS worktreePath
        FROM page LEFT JOIN questions ON questions.seq=page.root
        LEFT JOIN super_room_members author ON author.project=${p} AND author.handle=page.author
        LEFT JOIN orchestration_v2_projection_threads t ON t.thread_id=author.thread
        ORDER BY page.seq DESC
      `;
    const messages = yield* Effect.forEach(rows, ({ request, reference, root, ordinal, ...row }) =>
      Effect.gen(function* () {
        // The writer uses reply:<source seq>:<target handle> as its durable deduplication key.
        const match = row.author && /^reply:(\d+):/.exec(request);
        return {
          ...row,
          ...(root != null && ordinal != null ? { question: { seq: root, number: ordinal } } : {}),
          ...(match ? { parentSeq: Number(match[1]) } : {}),
          ...(reference ? { reference: yield* decodeReference(reference) } : {}),
        };
      }),
    );
    const answers =
      before !== undefined && messages.length
        ? yield* sql<RoomMessage>`
          SELECT a.seq,a.author,a.body AS text,a.posted_at AS postedAt,a.activity_at AS activityAt,d.seq AS parentSeq,json_extract(t.payload_json,'$.worktreePath') AS worktreePath
          FROM super_room_messages q JOIN super_room_deliveries d ON d.seq=q.seq AND d.state='done'
          JOIN super_room_messages a ON a.project=q.project AND a.request=('reply:' || d.seq || ':' || d.handle)
          LEFT JOIN super_room_members author ON author.project=q.project AND author.handle=a.author
          LEFT JOIN orchestration_v2_projection_threads t ON t.thread_id=author.thread
          WHERE q.project=${p} AND q.author IS NULL AND a.seq>${messages[0]?.seq ?? 0} AND q.seq BETWEEN ${messages.at(-1)?.seq ?? 0} AND ${messages[0]?.seq ?? 0}
          ORDER BY d.seq,a.seq
        `
        : [];
    const deliveries = messages.length
      ? yield* sql<
          Omit<SuperRoomView["deliveries"][number], "retryable"> & {
            canRetry: number;
            modelJson: string | null;
            previewRun: string | null;
          }
        >`
          SELECT d.seq,d.handle,d.state,d.detail,d.tokens,(${retryableFailure}) AS canRetry,d.model AS modelJson,
            CASE WHEN d.state='running' THEN d.run END AS previewRun,
            d.root AS rootSeq,reply.seq AS resultSeq,member.thread AS threadId,
            CASE WHEN d.state='queued' AND d.checked=0 THEN d.attempt END AS cancellableAttempt,
            CASE WHEN d.state='running' AND d.run IS NOT NULL AND d.stopping=0 THEN d.attempt END AS runningAttempt
          FROM super_room_deliveries d
          JOIN super_room_messages m ON m.seq=d.seq
          JOIN super_rooms room ON room.project=m.project
          LEFT JOIN super_room_members member ON member.project=m.project AND member.handle=d.handle
          LEFT JOIN super_room_messages reply ON reply.project=m.project AND reply.request='reply:' || d.seq || ':' || d.handle
          WHERE m.project=${p} AND d.seq BETWEEN ${messages.at(-1)?.seq ?? 0} AND ${messages[0]?.seq ?? 0}
          ORDER BY d.seq,d.handle
        `
      : [];
    const outbox = yield* Effect.forEach(
      yield* sql<{
        requestId: string;
        revision: number;
        text: string;
        mode: "auto" | "all" | "note" | null;
        reference: string | null;
      }>`SELECT substr(request,8) AS requestId, revision,body AS text,reply_mode AS mode,reference
        FROM super_room_outbox WHERE project=${p} ORDER BY position,id`,
      (row) =>
        Effect.gen(function* () {
          return {
            requestId: row.requestId,
            revision: row.revision,
            text: row.text,
            ...(row.mode ? { mode: row.mode } : {}),
            ...(row.reference ? { reference: yield* decodeReference(row.reference) } : {}),
          };
        }),
    );
    return {
      defaultHandle: defaultMember(room, roster),
      enabled: !!room.enabled,
      limit: room.handoff_limit,
      members: yield* Effect.forEach(roster, (m) =>
        Effect.map(decodeModel(m.model), (modelSelection) => ({
          handle: m.handle,
          threadId: ThreadId.make(m.thread),
          modelSelection,
        })),
      ),
      canEditQueued: outbox.some((item) => room.enabled || item.mode === "note"),
      turnActive: (yield* activeTurn(p)).length > 0,
      outbox,
      messages: [...messages].reverse(),
      answers,
      deliveries: yield* Effect.forEach(deliveries, ({ canRetry, modelJson, ...d }) =>
        Effect.gen(function* () {
          return {
            ...(modelJson ? { modelSelection: yield* decodeModel(modelJson) } : {}),
            ...d,
            retryable: Boolean(canRetry),
          };
        }),
      ),
    } satisfies Omit<SuperRoomView, "providers">;
  });
  const join = Effect.fn("SuperRoom.join")(function* (
    p: string,
    provider: RoomProvider,
    selection?: ModelSelection,
  ) {
    const handle = provider.handle;
    const model = yield* encodeModel(selection ?? provider.modelSelection);
    const [existing] = yield* sql<{
      model: string;
      pinned: number;
    }>`SELECT model,pinned FROM super_room_members WHERE project=${p} AND handle=${handle}`;
    if (existing) {
      if ((yield* decodeModel(existing.model)).instanceId !== provider.modelSelection.instanceId)
        return yield* refused("This address belongs to a different provider in the existing room.");
      if (selection)
        yield* sql`UPDATE super_room_members SET model=${model},pinned=1 WHERE project=${p} AND handle=${handle}`;
      else if (
        !existing.pinned &&
        provider.selectionSource !== "manual" &&
        existing.model !== model
      )
        yield* sql`UPDATE super_room_members SET model=${model} WHERE project=${p} AND handle=${handle}`;
      return;
    }
    if (!selection && provider.selectionSource === "manual")
      return yield* refused("Choose an available model.");
    const thread = roomMemberThreadId(yield* randomUuidV4);
    yield* sql`INSERT INTO super_room_members(project,handle,thread,model,pinned)
      VALUES (${p},${handle},${thread},${model},${selection ? 1 : 0})`;
  });
  const change = Effect.fn("SuperRoom.change")(function* (
    project: ProjectId,
    input: SuperRoomChange,
    providers: readonly RoomProvider[],
    roomId?: string,
  ) {
    const p = keyFor(project, roomId);
    const configure = Effect.fn(function* (selection: ModelSelection) {
      const provider = providers.find(
        (entry) => entry.handle === selection.instanceId && entry.handle !== DEV_REPLAY_INSTANCE_ID,
      );
      const model = provider?.models?.find((entry) => entry.slug === selection.model);
      if (!model || !provider) return yield* refused("Choose an available model.");
      const options = selection.options ?? [];
      if (
        new Set(options.map((o) => o.id)).size !== options.length ||
        options.some((option) => {
          const descriptor = model.capabilities?.optionDescriptors?.find((d) => d.id === option.id);
          if (descriptor?.type === "select")
            return !descriptor.options.some((v) => v.id === option.value);
          if (descriptor?.type === "boolean") return typeof option.value !== "boolean";
          return !(
            provider.modelSelection.model === selection.model &&
            provider.modelSelection.options?.some(
              (v) => v.id === option.id && v.value === option.value,
            )
          );
        })
      )
        return yield* refused("Choose an available model option.");
      yield* join(p, provider, selection);
    });
    if (input.kind === "duplicate") {
      const [source] = yield* header(p);
      if (!source) return yield* refused("Room unavailable.");
      const dest = keyFor(project, input.destination);
      const inserted =
        yield* sql`INSERT INTO super_rooms(project,owner,room_id,ordinal,enabled,handoff_limit,default_handle)
        SELECT ${dest},${project},${input.destination},COALESCE(MAX(ordinal),0)+1,1,${source.handoff_limit},${source.default_handle}
        FROM super_rooms WHERE owner=${project} ON CONFLICT(project) DO NOTHING RETURNING project`;
      if (inserted.length) {
        for (const member of yield* members(p)) {
          const thread = roomMemberThreadId(yield* randomUuidV4);
          yield* sql`INSERT INTO super_room_members(project,handle,thread,model,pinned) VALUES (${dest},${member.handle},${thread},${member.model},${member.pinned})`;
        }
      }
      return;
    }
    if (input.kind === "create") {
      if (!roomId) return yield* refused("A room ID is required.");
      const inserted =
        yield* sql`INSERT INTO super_rooms(project,owner,room_id,ordinal,enabled,handoff_limit)
        SELECT ${p},${project},${roomId},COALESCE(MAX(ordinal),0)+1,1,2 FROM super_rooms WHERE owner=${project}
        ON CONFLICT(project) DO NOTHING RETURNING project`;
      if (inserted.length) {
        if (input.selections) {
          if (new Set(input.selections.map((s) => s.instanceId)).size !== input.selections.length)
            return yield* refused("Choose an available room member.");
          for (const selection of input.selections) yield* configure(selection);
          return;
        }
        for (const provider of providers) {
          if (provider.modelSelection.instanceId !== DEV_REPLAY_INSTANCE_ID)
            yield* join(p, provider);
        }
      }
      return;
    }
    if (input.kind === "stopHandoff") {
      const updated = yield* sql`UPDATE super_room_deliveries SET stopping=1,waived=1
        WHERE seq=${input.seq} AND handle=${input.handle} AND attempt=${input.attempt}
        AND state='running' AND run IS NOT NULL AND (stopping=0 OR waived=1) AND seq IN (SELECT seq FROM super_room_messages WHERE project=${p})
        RETURNING seq`;
      if (!updated.length) return yield* refused("This handoff is no longer running.");
      return;
    }
    if (!roomId && input.kind !== "retry" && input.kind !== "cancelHandoff")
      yield* sql`INSERT INTO super_rooms(project,enabled,handoff_limit) VALUES (${p},1,2) ON CONFLICT(project) DO NOTHING`;
    const [room] = yield* header(p);
    if (!room) return yield* refused("No room delivery to retry.");
    if (input.kind === "archive") {
      yield* sql`UPDATE super_rooms SET archived=${Number(input.archived)} WHERE project=${p}`;
      return;
    }
    if (input.kind === "moveQueued") {
      yield* moveQueued(p, "person:" + input.requestId, "person:" + input.target, input.after);
      return;
    }
    if (input.kind === "removeQueued") {
      const deleted =
        yield* sql`DELETE FROM super_room_outbox WHERE project=${p} AND request=${"person:" + input.requestId} RETURNING id`;
      if (!deleted.length) return yield* refused("This message is no longer queued.");
      return;
    }
    if (input.kind === "rename") {
      yield* sql`UPDATE super_rooms SET title=${input.title} WHERE project=${p}`;
      return;
    }
    if (input.kind === "defaultMember") {
      const roster = yield* members(p);
      if (
        !roster.some((m) => m.handle === input.handle) ||
        !providers.some((m) => m.handle === input.handle)
      )
        return yield* refused("Choose an available room member.");
      yield* sql`UPDATE super_rooms SET default_handle=${input.handle} WHERE project=${p}`;
      return;
    }
    if (input.kind === "memberModel") {
      if (!(yield* members(p)).some((m) => m.handle === input.selection.instanceId))
        return yield* refused("Choose an available room member.");
      yield* configure(input.selection);
      return;
    }
    if (input.kind === "membership") {
      if (input.active) {
        const provider = providers.find((entry) => entry.handle === input.handle);
        if (!provider) return yield* refused("Provider is unavailable.");
        if (input.selection) {
          if (input.selection.instanceId !== input.handle)
            return yield* refused("Choose an available room member.");
          yield* configure(input.selection);
        } else yield* join(p, provider);
      }
      yield* sql`UPDATE super_room_members SET active=${Number(input.active)} WHERE project=${p} AND handle=${input.handle}`;
      if (!input.active && room.default_handle === input.handle)
        yield* sql`UPDATE super_rooms SET default_handle=NULL WHERE project=${p}`;
      if (!input.active)
        yield* sql`UPDATE super_room_deliveries SET
          stopping=1,
          attempt=attempt+CASE WHEN state='failed' OR (state='queued' AND checked=0) THEN 1 ELSE 0 END,
          state=CASE WHEN state='running' OR (state='queued' AND checked!=0) THEN state ELSE 'stopped' END
        WHERE handle=${input.handle} AND (state IN ('queued','running') OR (state='failed' AND stopping=0)) AND seq IN
        (SELECT seq FROM super_room_messages WHERE project=${p})`;
      return;
    }
    if (input.kind === "settings") {
      yield* sql`
        UPDATE super_rooms
        SET enabled=${Number(input.enabled)},handoff_limit=${input.limit},generation=generation+${Number(!!room.enabled && !input.enabled)}
        WHERE project=${p}
      `;
      if (!input.enabled)
        yield* sql`
          UPDATE super_room_deliveries
          SET state=CASE WHEN checked=0 THEN 'stopped' ELSE 'queued' END,stopping=CASE WHEN checked=0 THEN stopping ELSE 1 END,prompt=NULL
          WHERE state='queued'
          AND seq IN (SELECT seq
          FROM super_room_messages
          WHERE project=${p})
        `;
      return;
    }
    if (input.kind === "cancelHandoff") {
      // checked is set before the worker checks dispatch eligibility. Once claimed,
      // the run may already be entering the provider and must be stopped in its thread.
      const updated =
        yield* sql`UPDATE super_room_deliveries SET state='stopped',waived=1,prompt=NULL,attempt=attempt+1
        WHERE seq=${input.seq} AND handle=${input.handle} AND attempt=${input.attempt} AND state='queued' AND checked=0
        AND seq IN (SELECT seq FROM super_room_messages WHERE project=${p}) RETURNING seq`;
      if (!updated.length) return yield* refused("This handoff is no longer waiting for dispatch.");
      return;
    }
    if (input.kind === "retry") {
      if (!room.enabled) return yield* refused("Resume Super mode first.");
      const updated = yield* sql`
          UPDATE super_room_deliveries AS d
          SET state='queued', run=NULL, detail=NULL, checked=CASE WHEN run IS NULL THEN checked ELSE 0 END, attempt=attempt+CASE WHEN run IS NULL THEN 0 ELSE 1 END
          FROM super_room_messages source JOIN super_rooms room ON room.project=source.project
          JOIN super_room_members member ON member.project=room.project AND member.handle=${input.handle}
          WHERE source.project=${p} AND source.seq=d.seq AND d.seq=${input.seq} AND d.handle=member.handle
          AND ${retryableFailure}
          RETURNING seq
        `;
      if (!updated.length)
        return yield* refused("This delivery is no longer retryable. Send a new mention.");
      const provider = providers.find((entry) => entry.handle === input.handle);
      if (!provider) return yield* refused("This provider is no longer available in the project.");
      yield* join(p, provider);
      yield* sql`UPDATE super_room_deliveries SET model=(SELECT model FROM super_room_members WHERE project=${p} AND handle=${provider.handle}) WHERE seq=${input.seq} AND handle=${provider.handle}`;
      return;
    }
    const request = "person:" + input.requestId;
    const reference = input.reference ? yield* encodeReference(input.reference) : null;
    const [existing] = yield* sql<{
      reference: string | null;
      body: string;
      reply_mode: string | null;
      revision: number | null;
    }>`SELECT body,reply_mode,reference,NULL AS revision FROM super_room_messages WHERE project=${p} AND request=${request}
      UNION ALL SELECT body,reply_mode,reference,revision FROM super_room_outbox WHERE project=${p} AND request=${request}`;
    if (input.kind === "editQueued" && existing?.revision == null)
      return yield* refused("This message is no longer queued.");
    if (existing) {
      const sameRouting =
        existing.reference === reference && existing.reply_mode === (input.mode ?? null);
      if (sameRouting && existing.body === input.text) return;
      if (input.kind !== "editQueued") return yield* refused("This message ID was already used.");
      // Without a revision, an older editor can safely change only the body once
      // another edit may have changed the audience or quoted replies.
      const stale =
        input.previousRevision === undefined
          ? !sameRouting && existing.revision !== 0
          : existing.revision !== input.previousRevision;
      if (stale || existing.body !== input.previousText)
        return yield* refused("The queued message has changed.");
    }
    if (input.reference) {
      if (input.mode !== "auto")
        return yield* refused("Choose a recipient for the referenced reply.");
      const sources =
        yield* sql`SELECT seq FROM super_room_messages WHERE project=${p} AND author IS NOT NULL AND ${sql.in("seq", input.reference.seqs)}`;
      if (sources.length !== input.reference.seqs.length)
        return yield* refused("A referenced reply is unavailable in this room.");
    }
    if (!room.enabled && input.mode !== "note") return yield* refused("Resume Super mode first.");
    const membership = yield* sql<{
      handle: string;
      active: number;
    }>`SELECT handle,active FROM super_room_members WHERE project=${p} ORDER BY rowid`;
    const handles = providers
      .filter((provider) => {
        const member = membership.find((m) => m.handle === provider.handle);
        return member ? Boolean(member.active) : !roomId && !input.mode;
      })
      .map((provider) => provider.handle);
    const targets = new Set<RoomProvider>();
    const roster = membership.filter((member) => member.active);
    const tokens =
      input.mode === "note"
        ? []
        : input.reference
          ? [input.reference.handle]
          : roomAudienceTokens(
              roomMentionTokens(input.text),
              input.mode,
              roster,
              defaultMember(room, roster),
            );
    if (input.mode && input.mode !== "note" && !tokens.length)
      return yield* refused("Choose a member or save this message as a note.");
    for (const token of tokens) {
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
    for (const target of targets) yield* join(p, target);
    if (input.kind === "editQueued") {
      const updated =
        yield* sql`UPDATE super_room_outbox SET revision=revision+1,body=${input.text},reply_mode=${input.mode ?? null},
        reference=${reference},targets=${yield* encodeTargets([...targets].map((t) => t.handle))}
        WHERE project=${p} AND request=${request} AND revision=${existing?.revision ?? null} AND body=${input.previousText}
        RETURNING id`;
      if (!updated.length) return yield* refused("The queued message has changed.");
      return;
    }
    if (
      input.ordered &&
      ((yield* activeTurn(p)).length ||
        (yield* sql`SELECT 1 FROM super_room_outbox WHERE project=${p} LIMIT 1`).length)
    ) {
      yield* sql`INSERT INTO super_room_outbox(project,request,body,reply_mode,reference,targets,position)
        VALUES(${p},${request},${input.text},${input.mode ?? null},${reference},${yield* encodeTargets([...targets].map((t) => t.handle))},(SELECT COALESCE(MAX(position),0)+1 FROM super_room_outbox WHERE project=${p}))`;
      if (input.beforeQueued) yield* moveQueued(p, request, "person:" + input.beforeQueued, false);
      return;
    }
    const [message] = yield* sql<{
      seq: number;
    }>`INSERT INTO super_room_messages(project,request,body,reply_mode,reference,posted_at) VALUES(${p},${request},${input.text},${input.mode ?? null},${reference},strftime('%Y-%m-%dT%H:%M:%fZ','now')) RETURNING seq`;
    if (!message) return yield* refused("Could not store the message.");

    for (const target of targets) {
      const h = target.handle;
      yield* sql`
        INSERT INTO super_room_deliveries(seq,handle,root,generation,state)
        VALUES (${message.seq},${h},${message.seq},${room.generation},'queued')
      `;
    }
  });
  const runnable = sql<RoomWork>`SELECT COALESCE(room.owner,m.project) AS project,m.project AS roomKey,d.seq,d.handle,d.root,d.generation,d.wave,d.stopping,d.attempt,d.run,d.prompt,r.thread,COALESCE(d.model,r.model) AS model,r.cursor,s.thread AS sender
    FROM super_room_deliveries d JOIN super_room_messages m USING(seq)
    JOIN super_rooms room ON room.project=m.project
    JOIN super_room_members r ON r.project=m.project AND r.handle=d.handle AND (r.active=1 OR d.stopping=1)
    LEFT JOIN super_room_members s ON s.project=m.project AND s.handle=m.author
    WHERE d.state IN ('queued','running')
    AND (d.state='running' OR d.stopping=1 OR NOT EXISTS (
      SELECT 1 FROM super_room_deliveries peer WHERE peer.root=d.root AND peer.wave<d.wave
        AND (peer.state IN ('queued','running') OR (peer.waived=0 AND peer.state IN ('stopped','failed')))))
    AND (d.state='running' OR d.stopping=1 OR NOT EXISTS (
      SELECT 1 FROM super_room_deliveries prev JOIN super_room_messages pm ON pm.seq=prev.seq
      WHERE prev.handle=d.handle AND prev.state IN ('queued','running') AND pm.project=m.project AND (prev.root,prev.seq)<(d.root,d.seq)))
    ORDER BY d.checked,d.seq,d.handle LIMIT 16`;
  // A dependent must never dispatch without the previous waves' results. Settle it
  // before promoting the outbox, including queues left behind by an older server.
  const skipMissingResults = sql`
    UPDATE super_room_deliveries AS target SET state='stopped', prompt=NULL, attempt=attempt+1,
      detail='Missing required results: ' || missing.results || '.'
    FROM (
      SELECT job.seq,job.handle,group_concat('@' || d.handle || ' (#' || d.seq || ')', ', ' ORDER BY d.wave,d.seq,d.handle) AS results
      FROM super_room_deliveries job
      JOIN super_room_deliveries d ON d.root=job.root AND d.wave<job.wave
      JOIN super_room_messages source ON source.seq=d.seq
      JOIN super_rooms room ON room.project=source.project
      LEFT JOIN super_room_members member ON member.project=room.project AND member.handle=d.handle
      -- Match the super_room_work partial index before narrowing to queued handoffs.
      WHERE job.state IN ('queued','running') AND job.state='queued' AND job.stopping=0 AND job.wave>0
        AND d.waived=0 AND (d.state='stopped' OR (d.state='failed' AND NOT COALESCE((${retryableFailure}),0)))
      GROUP BY job.seq,job.handle
    ) missing WHERE target.seq=missing.seq AND target.handle=missing.handle`;
  // Publish one turn per room once all deliveries (including handoffs) have settled.
  const pending = sql.withTransaction(
    Effect.gen(function* () {
      yield* skipMissingResults;
      const ready = yield* sql<{ id: number; project: string }>`SELECT q.id,q.project
      FROM super_room_outbox q JOIN super_rooms r ON r.project=q.project
      WHERE r.enabled=1 AND NOT EXISTS (SELECT 1 FROM super_room_deliveries d
        JOIN super_room_messages m ON m.seq=d.seq WHERE m.project=q.project AND d.state IN ('queued','running'))
      AND q.id=(SELECT first.id FROM super_room_outbox first WHERE first.project=q.project ORDER BY first.position,first.id LIMIT 1)`;
      for (const item of ready) {
        const [message] = yield* sql<{
          seq: number;
        }>`INSERT INTO super_room_messages(project,request,body,reply_mode,reference,posted_at)
        SELECT project,request,body,reply_mode,reference,strftime('%Y-%m-%dT%H:%M:%fZ','now')
        FROM super_room_outbox WHERE id=${item.id} RETURNING seq`;
        if (!message) continue;
        yield* sql`INSERT INTO super_room_deliveries(seq,handle,root,generation,state)
        SELECT ${message.seq},t.value,${message.seq},r.generation,CASE WHEN member.active=1 THEN 'queued' ELSE 'stopped' END
        FROM super_room_outbox q JOIN super_rooms r ON r.project=q.project JOIN json_each(q.targets) t
        LEFT JOIN super_room_members member ON member.project=q.project AND member.handle=t.value
        WHERE q.id=${item.id}`;
        yield* sql`DELETE FROM super_room_outbox WHERE id=${item.id}`;
      }
      return yield* runnable;
    }),
  );
  const hasReadyOutbox = sql`SELECT 1 FROM super_room_outbox q JOIN super_rooms r USING(project) WHERE r.enabled=1 LIMIT 1`;
  const prepare = Effect.fn("SuperRoom.prepare")(function* (
    job: RoomWork,
    roster: readonly string[],
  ) {
    if (job.prompt) return (yield* allowed(job)) ? job.prompt : null;
    const [addressed] = yield* sql<{
      reference: string | null;
    }>`SELECT reference FROM super_room_messages WHERE project=${job.roomKey} AND seq=${job.seq}`;
    const reference = addressed?.reference
      ? yield* decodeReference(addressed.reference)
      : undefined;
    const messages = reference
      ? yield* sql<RoomMessage>`SELECT seq,author,body AS text FROM super_room_messages WHERE project=${job.roomKey} AND ${sql.in("seq", [job.seq, ...reference.seqs])} ORDER BY seq DESC`
      : yield* sql<RoomMessage>`
        SELECT seq,author,body AS text
        FROM super_room_messages
        WHERE project=${job.roomKey} AND (
          (seq>${Math.min(job.cursor, job.seq - 1)} AND seq<=${job.seq})
          OR (${job.wave}>0 AND (seq=${job.root} OR (root=${job.root} AND EXISTS (
            SELECT 1 FROM super_room_deliveries parent WHERE parent.root=${job.root}
              AND parent.wave<${job.wave} AND super_room_messages.request=('reply:' || parent.seq || ':' || parent.handle)
          ))))
        )
        ORDER BY seq DESC LIMIT 101
      `;
    const invited = (yield* members(job.roomKey))
      .map((m) => m.handle)
      .filter((handle) => roster.includes(handle));
    const prompt = roomPrompt(job.handle, invited, messages, reference?.seqs);
    const [prepared] = yield* sql<{
      prompt: string;
    }>`UPDATE super_room_deliveries SET prompt=COALESCE(prompt,${prompt})
      WHERE seq=${job.seq} AND handle=${job.handle} AND attempt=${job.attempt} AND state='queued' AND stopping=0
      RETURNING prompt`;
    return prepared?.prompt ?? null;
  });
  const allowed = (j: RoomWork) =>
    sql`
      SELECT 1
      FROM super_room_deliveries d
      JOIN super_rooms r ON r.project=${j.roomKey}
      WHERE d.seq=${j.seq} AND d.handle=${j.handle} AND d.state='queued' AND d.attempt=${j.attempt} AND d.stopping=0 AND r.enabled=1 AND r.generation=d.generation
    `.pipe(Effect.map((rows) => rows.length === 1));
  const sent = (j: RoomWork, run: string) =>
    sql.withTransaction(
      Effect.gen(function* () {
        const updated = yield* sql`
          UPDATE super_room_deliveries
          SET state='running',run=${run}
          WHERE seq=${j.seq} AND handle=${j.handle} AND attempt=${j.attempt} AND state IN ('stopped','queued') RETURNING seq
        `;
        if (!updated.length) return;
        yield* sql`UPDATE super_room_members SET cursor=MAX(cursor,${j.seq}) WHERE project=${j.roomKey} AND handle=${j.handle}`;
      }),
    );
  const fail = (j: RoomWork, reason: string) =>
    sql`
      UPDATE super_room_deliveries
      SET state='failed',detail=${reason.slice(0, 400)}
      WHERE seq=${j.seq} AND handle=${j.handle} AND attempt=${j.attempt} AND stopping=0 AND state IN ('queued','running')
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
        WHERE seq=${j.seq} AND handle=${j.handle} AND attempt=${j.attempt} AND state='running' AND stopping=0 AND run=${j.run}
        RETURNING seq
      `;
    if (!updated.length) return;
    const [message] = yield* sql<{
      seq: number;
    }>`
      INSERT INTO super_room_messages(project,request,author,body,root,posted_at)
      VALUES(${j.roomKey},${"reply:" + j.seq + ":" + j.handle},${j.handle},${reply.text},${j.root},strftime('%Y-%m-%dT%H:%M:%fZ','now'))
      RETURNING seq
    `;
    const [room] = yield* header(j.roomKey);
    if (!message || !room || !room.enabled || room.generation !== j.generation) return;
    const [root] = yield* sql<{
      reply_mode: string | null;
    }>`SELECT reply_mode FROM super_room_messages WHERE seq=${j.root}`;
    if (root?.reply_mode === "all") return;
    const [used] = yield* sql<{
      n: number;
    }>`SELECT COUNT(*) AS n FROM super_room_deliveries WHERE root=${j.root} AND seq!=root AND state!='limited'`;
    let remaining = room.handoff_limit - (used?.n ?? 0);
    const invited = (yield* members(j.roomKey)).map((m) => m.handle);
    const assigned = new Set(
      (yield* sql<{ handle: string }>`
      SELECT handle FROM super_room_deliveries WHERE root=${j.root} AND state!='limited'
    `).map((delivery) => delivery.handle),
    );
    for (const target of reply.targets) {
      const provider = providers.find((entry) => entry.handle === target);
      if (!invited.includes(target) || !provider || assigned.has(target)) continue;
      assigned.add(target);
      if (remaining > 0) yield* join(j.roomKey, provider);
      yield* sql`
        INSERT INTO super_room_deliveries(seq,handle,root,generation,wave,state)
        VALUES(${message.seq},${target},${j.root},${room.generation},${j.wave + 1},${remaining-- > 0 ? "queued" : "limited"})
      `;
    }
  });
  const directory = Effect.gen(function* () {
    const rows = yield* sql<{
      key: string;
      project: ProjectId;
      roomId: string | null;
      title: string | null;
      archived: number;
      ordinal: number | null;
      thread: ThreadId | null;
    }>`
      SELECT r.project AS key, COALESCE(r.owner,r.project) AS project,r.room_id AS roomId,r.ordinal,r.title,r.archived,m.thread FROM super_rooms r
      LEFT JOIN super_room_members m ON m.project = r.project
      ORDER BY r.rowid DESC, m.rowid`;
    const rooms = new Map<
      string,
      {
        projectId: ProjectId;
        roomId?: string;
        ordinal?: number;
        archived: boolean;
        title: string | null;
        memberThreadIds: ThreadId[];
      }
    >();
    for (const row of rows) {
      const room = rooms.get(row.key) ?? {
        projectId: row.project,
        archived: !!row.archived,
        title: row.title,
        ...(row.roomId && row.ordinal ? { roomId: row.roomId, ordinal: row.ordinal } : {}),
        memberThreadIds: [] as ThreadId[],
      };
      if (row.thread !== null) room.memberThreadIds.push(row.thread);
      rooms.set(row.key, room);
    }
    return [...rooms.values()];
  });
  return {
    directory,
    read: (p: ProjectId, before?: number, roomId?: string) =>
      sql.withTransaction(read(keyFor(p, roomId), before)),
    change: (
      p: ProjectId,
      c: SuperRoomChange,
      providers: readonly RoomProvider[],
      roomId?: string,
    ) => sql.withTransaction(change(p, c, providers, roomId)),
    dispatchedRun: (j: RoomWork, messageId: string) =>
      sql<{ run_id: string }>`SELECT run_id FROM orchestration_v2_projection_messages
        WHERE thread_id=${j.thread} AND message_id=${messageId} AND run_id IS NOT NULL`.pipe(
        Effect.map((rows) => rows[0]?.run_id ?? null),
      ),
    // Retain the stop fence: rejoining cannot retry an unconfirmed run or publish its late reply.
    giveUpStop: (j: RoomWork, detail: string) =>
      sql`UPDATE super_room_deliveries SET state='failed',detail=${detail},prompt=NULL
        WHERE seq=${j.seq} AND handle=${j.handle} AND attempt=${j.attempt} AND stopping=1 AND state IN ('queued','running')`,
    recordInterrupted: (j: RoomWork) =>
      sql`UPDATE super_room_deliveries SET state='stopped',prompt=NULL
        WHERE seq=${j.seq} AND handle=${j.handle} AND attempt=${j.attempt} AND ((run=${j.run} AND state='running') OR (stopping=1 AND run IS NULL AND state='queued'))`,
    pending,
    hasReadyOutbox,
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
      sql`UPDATE super_room_deliveries SET checked=unixepoch('subsec') WHERE seq=${j.seq} AND handle=${j.handle} AND attempt=${j.attempt} AND state IN ('queued','running')`,
  };
});
