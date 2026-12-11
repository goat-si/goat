import { Asset } from "expo-asset";

let editorUri: Promise<string> | null = null;

// Required lazily: the page is generated for Metro only, so test runners never resolve it.
function editorAsset(): number {
  const loaded: unknown = require("@goat/mobile-note-editor/note-editor.html");
  if (typeof loaded === "number") return loaded;
  if (typeof loaded === "object" && loaded !== null && "default" in loaded && typeof loaded.default === "number") {
    return loaded.default;
  }
  throw new Error("note editor page asset is missing");
}

/** Copies the bundled editor page to a readable file the first time a note opens. */
export function loadEditorUri(): Promise<string> {
  editorUri ??= Promise.resolve()
    .then(() => Asset.fromModule(editorAsset()).downloadAsync())
    .then((asset) => asset.localUri ?? asset.uri)
    .catch((error: unknown) => {
      editorUri = null;
      throw error;
    });
  return editorUri;
}
