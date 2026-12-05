// Preloaded into the engine helper (node --import): appends every stdin chunk the helper
// receives to $GOAT2_HELPER_RECORD. Creating the file proves the helper process started.
//
// It tees without changing the stream's mode: a 'data' listener here would put stdin into
// flowing mode before the helper attaches its own (main.ts), and chunks arriving in between
// (`initialize`) would be emitted with no helper listener. Wrapping emit records each 'data'
// event as the helper's listener gets it.
import { appendFileSync, writeFileSync } from "node:fs";

const record = process.env.GOAT2_HELPER_RECORD;
if (record) {
  writeFileSync(record, "");
  const stdin = process.stdin;
  const emit = stdin.emit;
  stdin.emit = function (event, ...args) {
    if (event === "data") {
      appendFileSync(record, args[0]);
    }
    return emit.call(this, event, ...args);
  };
}
