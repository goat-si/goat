// App.tsx mounts this host on every launch; the arrangement sheet (gestures, drag planner, thread
// list sections) loads the first time a person opens it from the thread list menu.
import { useAtomValue } from "@effect/atom-react";
import { createElement } from "react";
import { appAtomRegistry } from "../../state/atom-registry";
import { threadArrangementOpenAtom } from "../../state/thread-order";

type ThreadArrangementSheetModule = typeof import("./ThreadArrangementSheet");

let sheetModule: ThreadArrangementSheetModule | undefined;
function loadThreadArrangementSheet() {
  sheetModule ??= require("./ThreadArrangementSheet") as ThreadArrangementSheetModule;
  return sheetModule.ThreadArrangementSheet;
}

const closeThreadArrangement = () => appAtomRegistry.set(threadArrangementOpenAtom, false);

export function ThreadArrangementHost() {
  const open = useAtomValue(threadArrangementOpenAtom);
  return open
    ? createElement(loadThreadArrangementSheet(), { onClose: closeThreadArrangement })
    : null;
}
