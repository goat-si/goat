// Messages between the pasted-text viewer (pastedTextViewerModel.ts) and its worker (pastedText.worker.ts). Every
// message about a view of the body names that body (\`doc\`, raised by the viewer on each load or edit), so a late answer
// about an older body is dropped. Copy is the exception: it copies the worker's current body, so it never waits on an
// edit. Shaped after the file preview's worker protocol (components/files/largeTextProtocol.ts).
import type { PastedTextChipMeta } from "@goat2/client/composer-paste";
import type { PastedTextChunk, PastedTextMatch } from "./pastedTextIndex.ts";

export type PastedTextViewerRequest =
  | { readonly type: "load"; readonly doc: number; readonly text: string }
  | { readonly type: "chunk"; readonly doc: number; readonly chunk: number }
  | { readonly type: "search"; readonly doc: number; readonly generation: number; readonly query: string; readonly fromRow: number }
  | { readonly type: "match"; readonly doc: number; readonly generation: number; readonly at: number }
  | { readonly type: "edit"; readonly doc: number; readonly nextDoc: number; readonly row: number; readonly text: string }
  | { readonly type: "copy"; readonly requestId: number };

export type PastedTextViewerResult =
  | { readonly type: "meta"; readonly doc: number; readonly rowCount: number }
  | ({ readonly type: "chunk"; readonly doc: number; readonly chunk: number } & PastedTextChunk)
  | {
      readonly type: "search";
      readonly doc: number;
      readonly generation: number;
      readonly count: number;
      readonly done: boolean;
      readonly capped: boolean;
      /** Set once, on the first answer that has a match: where the search lands (from the current view). */
      readonly landing: ({ readonly at: number } & PastedTextMatch) | null;
    }
  | ({ readonly type: "match"; readonly doc: number; readonly generation: number; readonly at: number } & PastedTextMatch)
  | { readonly type: "edited"; readonly doc: number; readonly rowCount: number; readonly text: string; readonly meta: PastedTextChipMeta }
  | { readonly type: "copy"; readonly requestId: number; readonly blob: Blob }
  | { readonly type: "error"; readonly operation: PastedTextViewerRequest["type"]; readonly message: string };
