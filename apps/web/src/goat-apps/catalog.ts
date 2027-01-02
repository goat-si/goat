// The apps the hub offers. Each entry repeats the goat-app.json of the commit or the release it installs. The commits are also in official_apps.json of the host.
import type { CatalogEntry } from "./types.ts";

export const OFFICIAL_APPS_CATALOG = Object.freeze([
  {
    id: "goat-canvas",
    repoUrl: "https://github.com/goat-si/goat-canvas",
    formerShas: ["9559ecbf28202a21d410ec4f3f15d07d703df015", "11f297f1e4014e0a1c8bc4626552e32bb1e8594e"],
    pinnedSha: "8cd39cd2e3e104c9236ec0072248b9847902a582",
    release: {
      tag: "v0.2.0", assetName: "goat-canvas-v0.2.0.zip", commitSha: "8cd39cd2e3e104c9236ec0072248b9847902a582",
      assetSha256: "344dd7019d1c6da3d4ca419f2fc2cc5ac3df773388062efaa5741a887f44d0ca",
    },
    manifest: {
      schemaVersion: 1, id: "goat-canvas", slug: "goat_canvas", name: "GOAT Canvas", version: "0.2.0", level: 1,
      description: "Clean-room MIT HTML/CSS visual UI design canvas — works standalone in browser or inside GOAT with live sync, composer chips, and Everywhere ACP/MCP tools. Call read_guide({ topic: \"canvas-instructions\" }) first for authoring instructions.",
      runtime: { entry: "dist/index.html", bundleMaxBytes: 33_554_432, wasm: false },
      ui: { slots: ["rail", "right_dock", "tab"], defaultSlot: "right_dock", icon: "canvas" },
      permissions: { storage: true, composerChip: true, network: false, localAgent: true, bots: false, externalAcp: false },
      mcp: {
        namespace: "app.goat_canvas",
        tools: [
          { name: "read_guide", description: "Read curated GOAT Canvas authoring guides on demand by topic (start with \"canvas-instructions\")." },
          { name: "list_frames", description: "List artboard frames on the current or specified page with document freshness metadata." },
          { name: "read_layers", description: "Read the layer tree or sanitized HTML of a frame or layer." },
          { name: "find_layers", description: "Search layers by text, tag, or resolved CSS styles across frames with per-frame counts." },
          { name: "patch_layers", description: "Atomically apply layer patches with expectedRev. Call read_guide(\"canvas-instructions\") first for schema/layout rules." },
          { name: "read_selection", description: "Read the currently selected frame/layer IDs (also attached as composer chips)." },
          { name: "screenshot", description: "Render a PNG data URL snapshot of a frame or layer at 1x, 2x, or 3x scale." },
          { name: "read_code", description: "Export React+Tailwind, React inline-style, HTML fragment, standalone HTML, or Tailwind @theme CSS." },
          { name: "comments", description: "List, add, reply to, or resolve canvas comment pins." },
          { name: "create_component", description: "Promote a layer or artboard to a master component. See read_guide(\"components-and-overrides\") for rules." },
          { name: "instantiate_component", description: "Insert a linked component instance; edit layers to override. See read_guide(\"components-and-overrides\")." },
          { name: "list_tokens", description: "List document design tokens (Color, Spacing, Radius, Font) as JSON, :root CSS, or Tailwind @theme CSS." },
          { name: "patch_tokens", description: "Atomically upsert, rename, or delete design tokens (Color/Spacing/Radius/Font). See read_guide(\"tokens-and-themes\")." },
          { name: "import_html", description: "Import sanitized HTML+Tailwind (<=512 KiB, no JSX expressions). See read_guide(\"tailwind-and-export\")." },
          { name: "read_styles", description: "Read effective cascaded styles for 1 to 100 layers with all $token references expanded." },
          { name: "measure_layers", description: "Measure live or estimated layout bounds, textContent, component metadata, and rev for 1 to 100 layers." },
          { name: "list_fonts", description: "List loaded browser fonts, built-in stacks, and document-used font families, reporting missing families non-fatally." },
          { name: "patch_pages", description: "Atomically create, rename, reorder, or delete canvas pages. See read_guide(\"layout-and-typography\") for guards." },
        ],
      },
    },
  },
  {
    id: "goat-novel",
    repoUrl: "https://github.com/goat-si/goat-novel",
    formerShas: ["d2d4cca43c3be7733287c5f9def7b25bfa4e17ba"],
    pinnedSha: "f6771f11af89dc5630ec8436922c156a30ba5992",
    manifest: {
      schemaVersion: 1, id: "goat-novel", slug: "goat_novel", name: "GOAT Novel", version: "0.1.0", level: 1,
      description: "A Korean-first novel reader and writing studio with reading notes, a Story Bible and manuscript tools.",
      runtime: { entry: "dist/index.html", bundleMaxBytes: 2_097_152, wasm: false },
      ui: { slots: ["rail", "right_dock", "tab", "sidebar"], defaultSlot: "tab", icon: "book", sidebar: { mode: "declarative" } },
      permissions: { storage: true, composerChip: true, network: false, localAgent: true, bots: false, externalAcp: false },
      mcp: {
        namespace: "app.goat_novel",
        tools: [
          { name: "list_books", description: "List books and reading progress with the library revision." },
          { name: "read_chapter", description: "Read paragraphs and text. By default, refuse future chapters and stop at the cursor." },
          { name: "search_book", description: "Search paragraphs and return matching excerpts. By default, search only through the cursor." },
          { name: "read_bible", description: "Read the complete Story Bible or one section, including author-only information." },
          { name: "upsert_bible_entry", description: "Create or replace one Story Bible entry by ID. Supply aliases and knowledge for characters, title and planting details for foreshadowing." },
          { name: "write_chapter", description: "Replace a chapter at the expected library revision and mark the agent edit." },
          { name: "append_scene", description: "Append a scene to the manuscript. When omitted, expectedRev defaults to the current revision." },
          { name: "manage_notes", description: "List notes or supply expectedRev to add, update or remove one. Add and update require note. Update and remove require a note ID." },
          { name: "export_manuscript", description: "Export the entire manuscript including unread chapters as TXT or Markdown." },
        ],
      },
    },
  },
] as const satisfies readonly CatalogEntry[]);
