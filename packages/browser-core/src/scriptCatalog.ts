// The page scripts by id, for a host that names a script and an extension that runs its own copy of it.
// No Node or bundler API here: whoever builds the catalog reads and hashes the files.

/** Files of each script under page-scripts/. observe, canvas_focus, paste_virtual and replace_field have their helper files in one scope around them. */
export const PAGE_SCRIPT_FILES: Readonly<Record<string, readonly string[]>> = {
  active_input_kind: ["active_input_kind.js"],
  canvas_focus: ["parts/observe_fields.js", "parts/observe_names.js", "parts/secret_field.js", "parts/field_target.js", "canvas_focus.js"],
  card_frame: ["card_frame.js"],
  center_by_id: ["center_by_id.js"],
  challenge_probe: ["challenge_probe.js"],
  clear_session_storage: ["clear_session_storage.js"],
  collect_redaction: ["collect_redaction.js"],
  dom_settle: ["dom_settle.js"],
  file_input_by_id: ["file_input_by_id.js"],
  fill_fields: ["fill_fields.js"],
  fill_frame_proof: ["fill_frame_proof.js"],
  filled_input_watcher: ["filled_input_watcher.js"],
  match_value_by_id: ["match_value_by_id.js"],
  observe: ["parts/observe_fields.js", "parts/observe_names.js", "parts/observe_read.js", "observe.js"],
  page_wait: ["page_wait.js"],
  page_witness: ["page_witness.js"],
  paste_virtual: ["parts/observe_fields.js", "parts/observe_names.js", "parts/secret_field.js", "parts/field_target.js", "paste_virtual.js"],
  print_text: ["print_text.js"],
  query_selector: ["query_selector.js"],
  replace_field: ["parts/observe_fields.js", "parts/observe_names.js", "parts/secret_field.js", "parts/field_target.js", "replace_field.js"],
  select_option_by_id: ["select_option_by_id.js"],
  select_text_by_id: ["select_text_by_id.js"],
  sensitive_history: ["sensitive_history.js"],
  sensitive_history_read: ["sensitive_history_read.js"],
  sensitive_tracker: ["sensitive_tracker.js"],
  sensitive_values: ["sensitive_values.js"],
  set_value_by_id: ["set_value_by_id.js"],
  settle_target: ["settle_target.js"],
  site_probe: ["site_probe.js"],
  tab_fetch: ["tab_fetch.js"],
  upload_parts: ["upload_parts.js"],
};

export interface CataloguedScript {
  readonly text: string;
  readonly sha256: string;
}
export type ScriptCatalog = Readonly<Record<string, CataloguedScript>>;

/** Must equal OBSERVE_FN, PASTE_VIRTUAL_FN and REPLACE_FIELD_FN in crates/goat2-host-screen/src/direct_cdp/scripts.rs byte for byte. */
function assemble(texts: readonly string[]): string {
  const walk = texts.at(-1) ?? "";
  if (texts.length === 1) return walk;
  return "(function (opts, node) {\n" + texts.slice(0, -1).join("") + "return (\n" + walk + "\n)(opts, node);\n})";
}

export function buildScriptCatalog(read: (file: string) => string, sha256: (text: string) => string): ScriptCatalog {
  return Object.fromEntries(
    Object.entries(PAGE_SCRIPT_FILES).map(([id, files]) => {
      const text = assemble(files.map(read));
      return [id, { text, sha256: sha256(text) }];
    }),
  );
}

/** The text of a script, only when this copy is the one the hash names. */
export function findScript(catalog: ScriptCatalog, id: string, sha256: string | undefined): string | null {
  const script = Object.hasOwn(catalog, id) ? catalog[id] : undefined;
  return script !== undefined && script.sha256 === sha256 ? script.text : null;
}
