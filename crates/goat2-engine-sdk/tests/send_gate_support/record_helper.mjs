// Preloaded into the engine helper (node --import): appends every stdin chunk the helper
// receives to $GOAT2_HELPER_RECORD before the helper reads it. Creating the file proves the
// helper process started.
import { appendFileSync, writeFileSync } from "node:fs";

const record = process.env.GOAT2_HELPER_RECORD;
if (record) {
  writeFileSync(record, "");
  process.stdin.on("data", (chunk) => appendFileSync(record, chunk));
}
