import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  yield* sql`ALTER TABLE super_room_deliveries ADD COLUMN wave INTEGER NOT NULL DEFAULT 0`;
  yield* sql`ALTER TABLE super_room_deliveries ADD COLUMN stopping INTEGER NOT NULL DEFAULT 0`;
  yield* sql`WITH RECURSIVE waves(seq,handle,wave) AS (
    SELECT seq,handle,0 FROM super_room_deliveries WHERE seq=root
    UNION ALL
    SELECT child.seq,child.handle,parent.wave+1 FROM waves parent
    JOIN super_room_messages reply ON reply.request=('reply:' || parent.seq || ':' || parent.handle)
    JOIN super_room_deliveries child ON child.seq=reply.seq
  ) UPDATE super_room_deliveries AS d SET wave=COALESCE((
    SELECT wave FROM waves WHERE seq=d.seq AND handle=d.handle
  ),0) WHERE d.seq!=d.root`;
  yield* sql`UPDATE super_room_deliveries SET prompt=NULL WHERE wave>0 AND state='queued'`;
  // Old membership removal fenced the attempt and forgot the run, including sends
  // committed to orchestration just before the room worker recorded their run id.
  yield* sql`UPDATE super_room_deliveries AS d SET run=r.run_id,state='running',stopping=1
    FROM super_room_messages source
    JOIN super_room_members member ON member.project=source.project
    JOIN orchestration_v2_projection_runs r ON r.thread_id=member.thread
    WHERE source.seq=d.seq AND member.handle=d.handle AND d.state='stopped'
      AND r.status NOT IN ('completed','failed','interrupted','cancelled','rolled_back')
      AND (r.run_id=d.run OR (d.run IS NULL AND d.checked!=0 AND EXISTS (
        SELECT 1 FROM orchestration_v2_projection_messages receipt WHERE receipt.thread_id=member.thread
          AND receipt.run_id=r.run_id AND receipt.message_id='super:' || d.seq || ':' || d.handle || ':' || (d.attempt-1)
      )))`;
  yield* sql`CREATE INDEX super_room_delivery_wave ON super_room_deliveries(root,wave,state)`;
});
