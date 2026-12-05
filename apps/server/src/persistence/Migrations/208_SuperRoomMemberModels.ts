import * as Effect from "effect/Effect";
import * as SqlClient from "effect/sql/SqlClient";

export default Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  yield* sql`ALTER TABLE super_room_members ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0`;
  yield* sql`ALTER TABLE super_room_deliveries ADD COLUMN model TEXT`;
  yield* sql`CREATE TRIGGER super_room_delivery_model AFTER INSERT ON super_room_deliveries
    BEGIN
      UPDATE super_room_deliveries SET model=(
        SELECT r.model FROM super_room_members r JOIN super_room_messages m ON m.project=r.project
        WHERE m.seq=NEW.seq AND r.handle=NEW.handle
      ) WHERE seq=NEW.seq AND handle=NEW.handle;
    END`;
});
