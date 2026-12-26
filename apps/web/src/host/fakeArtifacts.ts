// The demo host's durable artifacts (GOAT Artifacts P1-D, scene "artifacts"): an in-memory store per machine that
// answers the UI socket's artifact frames as goat2-host does (docs/design/artifacts-p1d.md section 2), publishes
// artifact_updated to subscribers, and opens renders at the dev server's demo render route (vite.config.ts), which sends
// the real route's frame headers. Not a store: nothing is persisted, there is no storage bridge.
import type { ArtifactRecord, ArtifactShareAction, ArtifactVersionRecord, HostFrame, MachineRef } from "@goat2/contracts-rs";
import { FakeArtifactShares } from "./fakeArtifactShares.ts";
import { fakeLibraryChange, fakeLibraryRead } from "./fakeArtifactLibrary.ts";

export type FakeArtifactAnswer =
  | { readonly ok: true; readonly value: Record<string, unknown> }
  | { readonly ok: false; readonly code: string; readonly reason: string; readonly message: string };

interface StoredArtifact {
  record: ArtifactRecord;
  versions: { readonly record: ArtifactVersionRecord; readonly text: string }[];
}

interface Scope {
  readonly artifacts: Map<string, StoredArtifact>;
  readonly subs: Set<string>;
  /** clientRequestId -> the write it made (the store's request ledger). */
  readonly ledger: Map<string, { readonly args: string; readonly artifactId: string; readonly version: number }>;
  readonly deleted: Map<string, { readonly args: string; readonly artifact: ArtifactRecord }>;
  readonly files: Map<string, string>;
}

/** The dev server route that keeps a demo frame's text and serves it with the render route's headers (vite.config.ts):
 * POST {html, ancestor} answers {token}; GET <path>/<token>/index.html serves it. */
export const DEMO_ARTIFACT_RENDER_PATH = "/__goat2-demo/artifact-render";

function hex(n: number): string {
  return n.toString(16).padStart(8, "0");
}

/** FNV-1a stand-in for the store's SHA-256 (the demo only needs a stable, text-dependent value). */
function demoHash(text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i += 1) { h ^= text.charCodeAt(i); h = Math.imul(h, 0x01000193) >>> 0; }
  return hex(h).repeat(8);
}

export interface FakeArtifactSeed {
  readonly machine: MachineRef | null;
  readonly title: string;
  readonly kind: string;
  readonly projectId?: string;
  readonly threadId?: string;
  readonly purpose?: string;
  /** Oldest first; one version per entry. */
  readonly texts: readonly string[];
  readonly createdAtMs: number;
  /** A fixed id (the timeline's artifact chips name it); else the next demo id. */
  readonly artifactId?: string;
}

/** ART-UX: the seeded artifacts the demo timeline's artifact.create / update rows name (demoWorld.ts withArtifactCalls). */
export const DEMO_ARTIFACT_IDS = {
  flicker: "art_" + "0f1c".repeat(8),
  studio: "art_" + "5d10".repeat(8),
  studyGuide: "art_" + "9e7a".repeat(8),
} as const;

export class FakeArtifacts {
  private readonly scopes = new Map<string, Scope>();
  private readonly shares = new FakeArtifactShares();
  private seq = 0;
  private renders = 0;
  private revision = 1;
  private readonly emit: (frame: HostFrame) => void;
  private readonly now: () => number;
  constructor(emit: (frame: HostFrame) => void, now: () => number) {
    this.emit = emit;
    this.now = now;
  }

  private scope(machine: MachineRef | null | undefined): Scope {
    const key = machine ? machine.nodeId : "";
    let scope = this.scopes.get(key);
    if (!scope) {
      scope = { artifacts: new Map(), subs: new Set(), ledger: new Map(), deleted: new Map(), files: new Map() };
      this.scopes.set(key, scope);
    }
    return scope;
  }

  private nextId(prefix: string): string {
    this.seq += 1;
    return prefix + "_demo" + String(this.seq).padStart(4, "0");
  }

  seed(seed: FakeArtifactSeed) {
    const scope = this.scope(seed.machine);
    const artifactId = seed.artifactId ?? this.nextId("art");
    const stored: StoredArtifact = { record: undefined as unknown as ArtifactRecord, versions: [] };
    seed.texts.forEach((text, index) => {
      const at = seed.createdAtMs + index * 60_000;
      stored.versions.push({ text, record: this.versionRecord(artifactId, index + 1, text, index === 0 ? "create" : "replace", at) });
    });
    const latest = stored.versions[stored.versions.length - 1];
    if (!latest) return;
    stored.record = {
      artifactId, title: seed.title, kind: seed.kind, status: "active",
      ...(seed.projectId ? { projectId: seed.projectId } : {}),
      ...(seed.threadId ? { threadId: seed.threadId, sourceKind: "thread", sourceId: seed.threadId } : {}),
      purpose: seed.purpose ?? "other", purposeSource: "rule",
      latestVersion: latest.record.version, latestVersionId: latest.record.versionId,
      capabilities: { ai: false, storage: false, offlineSnapshot: false, share: false },
      origin: "local", createdAtMs: seed.createdAtMs, updatedAtMs: latest.record.createdAtMs, versionCount: stored.versions.length, pinnedCount: 0,
    };
    scope.artifacts.set(artifactId, stored);
  }

  private versionRecord(artifactId: string, version: number, text: string, change: string, at: number): ArtifactVersionRecord {
    const bytes = new TextEncoder().encode(text).length;
    return { artifactId, version, versionId: this.nextId("ver"), contentSha256: demoHash(text), rawBytes: bytes, storedBytes: bytes, pinned: false, change, createdAtMs: at };
  }

  subscribe(subId: string, machine: MachineRef | null | undefined) {
    this.scope(machine).subs.add(subId);
  }

  unsubscribe(subId: string): boolean {
    for (const scope of this.scopes.values()) if (scope.subs.delete(subId)) return true;
    return false;
  }

  private publish(scope: Scope, artifact: ArtifactRecord, deleted = false) {
    this.revision += 1;
    for (const subId of scope.subs) this.emit({ type: "artifact_updated", subId, artifact, ...(deleted ? { deleted: true } : {}) });
  }

  /** ART-UX (scene "artifacts-fleet"): how another machine answers through the connected host: after delayMs, or with
   * remote_unreachable as goat2-host answers for a machine it cannot reach (ui_panel.rs), or as one too old for the library. */
  private readonly answers = new Map<string, { readonly delayMs: number; readonly unreachable: boolean; readonly outdated: boolean }>();
  setMachineAnswer(nodeId: string, answer: { readonly delayMs?: number; readonly unreachable?: boolean; readonly outdated?: boolean }) {
    this.answers.set(nodeId, { delayMs: answer.delayMs ?? 0, unreachable: answer.unreachable === true, outdated: answer.outdated === true });
  }

  /** One of the artifact command frames; null when the frame is not one of them. */
  command(frame: { readonly type: string; readonly clientRequestId?: string; readonly machine?: MachineRef } & Record<string, unknown>, shellOrigin: string): FakeArtifactAnswer | Promise<FakeArtifactAnswer> | null {
    const behaviour = frame.machine ? this.answers.get(frame.machine.nodeId) : undefined;
    if (!behaviour || !frame.type.startsWith("artifact_")) return this.commandNow(frame, shellOrigin);
    const label = frame.machine?.name || frame.machine?.nodeId || "";
    return new Promise((resolve) => {
      setTimeout(() => {
        if (behaviour.unreachable) {
          resolve({ ok: false, code: "unavailable", reason: "remote_unreachable", message: label + " is offline or unreachable" });
          return;
        }
        // As goat2-host answers for a peer without artifact_library/1: its artifacts can only be listed.
        if (behaviour.outdated && (frame.type === "artifact_query" || frame.type === "artifact_facets")) {
          resolve({ ok: false, code: "unavailable", reason: "remote_outdated", message: label + " runs an older GOAT" });
          return;
        }
        void Promise.resolve(this.commandNow(frame, shellOrigin)).then((answer) => resolve(answer ?? { ok: false, code: "unavailable", reason: "not_available", message: "Not an artifact command." }));
      }, behaviour.delayMs);
    });
  }

  private commandNow(frame: { readonly type: string; readonly clientRequestId?: string; readonly machine?: MachineRef } & Record<string, unknown>, shellOrigin: string): FakeArtifactAnswer | Promise<FakeArtifactAnswer> | null {
    const scope = this.scope(frame.machine);
    const find = (id: unknown) => (typeof id === "string" ? scope.artifacts.get(id) : undefined);
    const missing: FakeArtifactAnswer = { ok: false, code: "not_found", reason: "not_found", message: "No such artifact." };
    const read = fakeLibraryRead(frame, [...scope.artifacts.values()].map((a) => a.record), this.revision, (versionId, artifactId) => {
      const known = find(artifactId);
      for (const a of known ? [known] : scope.artifacts.values()) {
        const version = a.versions.find((v) => v.record.versionId === versionId);
        if (version) return { record: a.record, text: version.text };
      }
      return null;
    });
    if (read) return read;
    switch (frame.type) {
      case "artifact_set_archived":
      case "artifact_set_purpose":
      case "artifact_mark_opened": {
        const a = find(frame.artifactId);
        if (!a) return missing;
        a.record = fakeLibraryChange(frame, a.record, this.now()) ?? a.record;
        this.publish(scope, a.record);
        return { ok: true, value: { artifactDetail: { artifact: a.record, versions: [...a.versions].reverse().map((v) => v.record) } } };
      }
      case "artifact_list": {
        const limit = typeof frame.limit === "number" ? Math.min(Math.max(frame.limit, 1), 100) : 50;
        const all = [...scope.artifacts.values()].map((a) => a.record)
          .filter((a) => (typeof frame.projectId !== "string" || a.projectId === frame.projectId) && (typeof frame.threadId !== "string" || a.threadId === frame.threadId))
          .sort((a, b) => b.createdAtMs - a.createdAtMs);
        const start = typeof frame.cursor === "string" ? Number(frame.cursor) || 0 : 0;
        const page = all.slice(start, start + limit);
        return { ok: true, value: { artifactList: { artifacts: page, ...(start + limit < all.length ? { nextCursor: String(start + limit) } : {}) } } };
      }
      case "artifact_get": {
        const a = find(frame.artifactId);
        if (!a) return missing;
        return { ok: true, value: { artifactDetail: { artifact: a.record, versions: [...a.versions].reverse().map((v) => v.record) } } };
      }
      case "artifact_read_text": {
        const a = find(frame.artifactId);
        if (!a) return missing;
        const v = typeof frame.version === "number" ? a.versions.find((x) => x.record.version === frame.version) : a.versions[a.versions.length - 1];
        if (!v) return { ok: false, code: "not_found", reason: "not_found", message: "No such version." };
        return { ok: true, value: { artifactText: { artifact: a.record, version: v.record, text: v.text } } };
      }
      case "artifact_share": {
        const a = find(frame.artifactId);
        if (!a) return missing;
        return this.shares.answer(a.record, frame.action as ArtifactShareAction, (version) => a.versions.find((x) => x.record.version === version)?.text ?? null, this.now());
      }
      case "artifact_create":
      case "artifact_promote":
      case "artifact_restore":
      case "artifact_update":
        return this.write(scope, frame);
      case "artifact_rename":
      case "artifact_set_starred": {
        const a = find(frame.artifactId);
        if (!a) return missing;
        if (frame.type === "artifact_rename") {
          const title = typeof frame.title === "string" ? frame.title.trim() : "";
          if (!title || [...title].length > 200 || /\p{Cc}/u.test(title)) return { ok: false, code: "invalid_request", reason: "invalid_title", message: "Invalid title." };
          a.record = { ...a.record, title, updatedAtMs: this.now() };
        } else a.record = { ...a.record, starred: frame.starred === true };
        this.publish(scope, a.record);
        return { ok: true, value: { artifactDetail: { artifact: a.record, versions: [...a.versions].reverse().map((v) => v.record) } } };
      }
      case "artifact_delete": {
        const args = JSON.stringify({ artifactId: frame.artifactId, expectedVersion: frame.expectedVersion });
        const prior = frame.clientRequestId ? scope.deleted.get(frame.clientRequestId) : undefined;
        if (prior) return prior.args === args ? { ok: true, value: { artifactDeleted: { artifact: prior.artifact, replayed: true } } } : { ok: false, code: "conflict", reason: "idempotency_conflict", message: "This request key was used for another delete." };
        const a = find(frame.artifactId);
        if (!a) return missing;
        if (frame.expectedVersion !== a.record.latestVersion) return { ok: false, code: "conflict", reason: "version_conflict", message: "The artifact changed; open its latest version and try again." };
        scope.artifacts.delete(a.record.artifactId);
        if (frame.clientRequestId) scope.deleted.set(frame.clientRequestId, { args, artifact: a.record });
        this.publish(scope, a.record, true);
        return { ok: true, value: { artifactDeleted: { artifact: a.record, replayed: false } } };
      }
      case "artifact_save_to_workspace": {
        const a = find(frame.artifactId);
        if (!a) return missing;
        const path = typeof frame.path === "string" ? frame.path : "";
        if (!path || path.startsWith("/") || path.split(/[\\/]/).some((part) => !part || part === ".." || part === ".git") || typeof frame.threadId !== "string" || !frame.threadId) return { ok: false, code: "invalid_request", reason: "invalid_path", message: "Invalid workspace path." };
        const v = typeof frame.version === "number" ? a.versions.find((x) => x.record.version === frame.version) : a.versions.at(-1);
        if (!v) return { ok: false, code: "not_found", reason: "not_found", message: "No such version." };
        const key = frame.threadId + "\u0000" + path;
        const overwritten = scope.files.has(key);
        if (overwritten && frame.overwrite !== true) return { ok: false, code: "conflict", reason: "file_exists", message: "The file already exists." };
        scope.files.set(key, v.text);
        return { ok: true, value: { artifactSaved: { artifactId: a.record.artifactId, version: v.record.version, path, bytes: new TextEncoder().encode(v.text).length, overwritten } } };
      }
      case "artifact_set_pinned": {
        // The host's retention pin (goat2-host-store artifacts): at most 25 pinned versions per artifact.
        const a = find(frame.artifactId);
        if (!a) return missing;
        const index = a.versions.findIndex((x) => x.record.version === frame.version);
        const target = a.versions[index];
        if (!target) return { ok: false, code: "not_found", reason: "not_found", message: "No such version." };
        const pinned = frame.pinned === true;
        if (pinned && !target.record.pinned && a.versions.filter((x) => x.record.pinned).length >= 25) {
          return { ok: false, code: "conflict", reason: "pinned_version_limit_exceeded", message: "This artifact already has 25 pinned versions." };
        }
        a.versions[index] = { text: target.text, record: { ...target.record, pinned } };
        a.record = { ...a.record, pinnedCount: a.versions.filter((x) => x.record.pinned).length };
        this.publish(scope, a.record);
        return { ok: true, value: { artifactDetail: { artifact: a.record, versions: [...a.versions].reverse().map((v) => v.record) } } };
      }
      case "artifact_render_open": {
        const a = find(frame.artifactId);
        if (!a) return missing;
        if (a.record.kind !== "html") return { ok: false, code: "invalid_request", reason: "unsupported_kind", message: "Only HTML artifacts render in a frame." };
        const v = typeof frame.version === "number" ? a.versions.find((x) => x.record.version === frame.version) : a.versions[a.versions.length - 1];
        if (!v) return { ok: false, code: "not_found", reason: "not_found", message: "No such version." };
        this.renders += 1;
        const frameGeneration = this.renders;
        const record = a.record;
        return fetch(DEMO_ARTIFACT_RENDER_PATH, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ html: v.text, ancestor: shellOrigin }) })
          .then((response) => (response.ok ? response.json() as Promise<{ readonly token?: string }> : Promise.reject(new Error(String(response.status)))))
          .then((body): FakeArtifactAnswer => ({ ok: true, value: { artifactRender: {
            renderUrl: DEMO_ARTIFACT_RENDER_PATH + "/" + String(body.token) + "/index.html", expiresAt: this.now() + 3_600_000,
            artifactId: record.artifactId, version: v.record.version, versionId: v.record.versionId, contentSha256: v.record.contentSha256,
            frameGeneration, capabilities: { storage: false },
          } } }))
          .catch((): FakeArtifactAnswer => ({ ok: false, code: "unavailable", reason: "not_available", message: "The demo render route is not served here." }));
      }
      default:
        return null;
    }
  }

  private write(scope: Scope, frame: { readonly type: string; readonly clientRequestId?: string } & Record<string, unknown>): FakeArtifactAnswer {
    const key = frame.clientRequestId ?? "";
    const args = JSON.stringify({ ...frame, reqId: undefined, clientRequestId: undefined });
    const prior = key ? scope.ledger.get(key) : undefined;
    if (prior) {
      if (prior.args !== args) return { ok: false, code: "conflict", reason: "idempotency_conflict", message: "This request key was used for another write." };
      const a = scope.artifacts.get(prior.artifactId);
      const v = a?.versions.find((x) => x.record.version === prior.version);
      if (a && v) return { ok: true, value: { artifactWrite: { artifact: a.record, version: v.record, replayed: true } } };
    }
    const at = this.now();
    let stored: StoredArtifact;
    let version: { readonly record: ArtifactVersionRecord; readonly text: string };
    if (frame.type === "artifact_restore" || frame.type === "artifact_update") {
      const a = typeof frame.artifactId === "string" ? scope.artifacts.get(frame.artifactId) : undefined;
      if (!a) return { ok: false, code: "not_found", reason: "not_found", message: "No such artifact." };
      if (frame.expectedVersion !== a.record.latestVersion) return { ok: false, code: "conflict", reason: "version_conflict", message: "The artifact changed; open its latest version and try again." };
      const from = a.versions.find((x) => x.record.version === frame.version);
      stored = a;
      let text: string;
      if (frame.type === "artifact_restore") {
        if (!from) return { ok: false, code: "not_found", reason: "not_found", message: "No such version." };
        text = from.text;
      } else text = String(frame.text ?? "");
      version = { text, record: this.versionRecord(a.record.artifactId, a.record.latestVersion + 1, text, frame.type === "artifact_restore" ? "restore" : "replace", at) };
      a.versions.push(version);
    } else {
      const text = frame.type === "artifact_promote" ? "<!doctype html><html><body><p>" + String(frame.path ?? "") + "</p></body></html>" : String(frame.text ?? "");
      const artifactId = this.nextId("art");
      version = { text, record: this.versionRecord(artifactId, 1, text, "create", at) };
      stored = { record: undefined as unknown as ArtifactRecord, versions: [version] };
      const title = typeof frame.title === "string" && frame.title.trim() ? frame.title.trim() : "Untitled";
      stored.record = {
        artifactId, title, kind: typeof frame.kind === "string" ? frame.kind : "html", status: "active",
        ...(typeof frame.projectId === "string" ? { projectId: frame.projectId } : {}),
        ...(typeof frame.threadId === "string" ? { threadId: frame.threadId } : {}),
        latestVersion: 1, latestVersionId: version.record.versionId,
        capabilities: { ai: false, storage: false, offlineSnapshot: false, share: false },
        origin: frame.type === "artifact_promote" ? "imported" : "local", createdAtMs: at, updatedAtMs: at,
      };
      scope.artifacts.set(artifactId, stored);
    }
    stored.record = { ...stored.record, latestVersion: version.record.version, latestVersionId: version.record.versionId, updatedAtMs: at, versionCount: stored.versions.length, pinnedCount: stored.versions.filter((v) => v.record.pinned).length };
    if (key) scope.ledger.set(key, { args, artifactId: stored.record.artifactId, version: version.record.version });
    this.publish(scope, stored.record);
    return { ok: true, value: { artifactWrite: { artifact: stored.record, version: version.record, replayed: false } } };
  }
}

/** Scene "artifacts": a few artifacts on this machine (two with several versions) and one on Mac Studio. */
export function seedDemoArtifacts(store: FakeArtifacts, nowMs: number) {
  const hour = 3_600_000;
  const page = (title: string, body: string) => "<!doctype html><html><head><meta charset=utf-8><title>" + title + "</title><style>body{font:14px system-ui,sans-serif;margin:24px;color:#111}h1{font-size:18px}li{margin:4px 0}</style></head><body>" + body + "</body></html>";
  store.seed({
    machine: null, artifactId: DEMO_ARTIFACT_IDS.flicker, title: "Sidebar flicker report", kind: "html", projectId: "api-server", threadId: "t-billing", createdAtMs: nowMs - 6 * hour,
    texts: [
      page("Sidebar flicker report", "<h1 id=t>Sidebar flicker report</h1><p>Rows remount on every switch.</p>"),
      page("Sidebar flicker report", "<h1 id=t>Sidebar flicker report</h1><p>Rows keep their keys.</p><ul><li>Keyed by thread id</li></ul>"),
      page("Sidebar flicker report", "<h1 id=t>Sidebar flicker report v3</h1><p>Rows keep their keys.</p><ul><li>Keyed by thread id</li><li>Memoized row renderer</li></ul>"),
    ],
  });
  store.seed({
    machine: null, title: "Release checklist", kind: "markdown", projectId: "api-server", createdAtMs: nowMs - 26 * hour,
    texts: ["# Release checklist\n\n- [ ] Tag\n- [ ] Notes\n", "# Release checklist\n\n- [x] Tag\n- [ ] Notes\n- [ ] Announce\n"],
  });
  store.seed({
    machine: null, title: "Deploy flow", kind: "mermaid", projectId: "web-dashboard", createdAtMs: nowMs - 3 * hour,
    texts: ["flowchart LR\n  A[Build] --> B[Test] --> C[Deploy]\n"],
  });
  store.seed({
    machine: { nodeId: "studio-node", name: "Mac Studio" }, artifactId: DEMO_ARTIFACT_IDS.studio, title: "Fleet load dashboard", kind: "html", projectId: "goat", createdAtMs: nowMs - 2 * hour,
    texts: [page("Fleet load dashboard", "<h1 id=t>Fleet load dashboard</h1><p>Served by Mac Studio.</p>")],
  });
}

/** Scene "bot-file-links" (e2e/bot-panel-links.spec.ts): the study guide the Reviewer bot saved as an artifact. */
export function seedDemoBotArtifact(store: FakeArtifacts, nowMs: number, machine: { readonly nodeId: string; readonly name: string } | null = null) {
  store.seed({
    machine, artifactId: DEMO_ARTIFACT_IDS.studyGuide, title: "GEHI084 study guide", kind: "markdown", projectId: "opencodex", threadId: "t-reviewer", createdAtMs: nowMs - 600_000,
    texts: ["# GEHI084 study guide\n\n- Weeks 1-7: summarized\n- Weeks 8-14: examples to add\n"],
  });
}

/** Scene "artifacts-fleet" (ART-UX flicker check, e2e/artifacts.spec.ts): eight machines that answer at different times,
 * four with artifacts, one never reachable. */
/** Scene "artifacts-gallery" (artifact viewer polish, e2e/artifacts-viewer-polish.spec.ts): the "artifacts" seed plus one
 * artifact of every remaining kind, each with a second version so the compare view has something to show. */
export function seedDemoArtifactGallery(store: FakeArtifacts, nowMs: number) {
  seedDemoArtifacts(store, nowMs);
  const minute = 60_000;
  store.seed({
    machine: null, title: "Latency review", kind: "markdown", projectId: "api-server", threadId: "t-billing", createdAtMs: nowMs - 40 * minute,
    texts: [
      "# Latency review\n\nThe p95 of the sidebar switch went from 180 ms to 64 ms.\n\n## Findings\n\n- Rows remounted on every switch\n- The list measured twice per frame\n",
      [
        "# Latency review",
        "",
        "The p95 of a sidebar switch went from **180 ms to 64 ms** after rows kept their keys and the list stopped measuring twice per frame.",
        "",
        "> Keep the row renderer memoized: a new closure per render undoes most of the gain.",
        "",
        "## Findings",
        "",
        "| Stage | Before | After |",
        "|---|---:|---:|",
        "| Parse | 22 ms | 21 ms |",
        "| Layout | 96 ms | 28 ms |",
        "| Paint | 62 ms | 15 ms |",
        "",
        "1. Rows remounted on every switch.",
        "2. The list measured twice per frame.",
        "3. The scrollbar forced a third layout.",
        "",
        "## Next",
        "",
        "- [x] Key rows by thread id",
        "- [ ] Drop the second measure pass",
        "",
        "```ts",
        "const key = threadKey(card.id, card.machine);",
        "```",
        "",
      ].join("\n"),
    ],
  });
  const svg = (accent: string, label: string) => [
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 480 200" width="480" height="200">',
    '<rect x="16" y="70" width="120" height="60" rx="10" fill="none" stroke="#6b7280" stroke-width="2"/>',
    '<text x="76" y="105" text-anchor="middle" font-family="system-ui" font-size="15" fill="#374151">Client</text>',
    '<rect x="180" y="70" width="120" height="60" rx="10" fill="none" stroke="' + accent + '" stroke-width="2"/>',
    '<text x="240" y="105" text-anchor="middle" font-family="system-ui" font-size="15" fill="#374151">' + label + "</text>",
    '<rect x="344" y="70" width="120" height="60" rx="10" fill="none" stroke="#6b7280" stroke-width="2"/>',
    '<text x="404" y="105" text-anchor="middle" font-family="system-ui" font-size="15" fill="#374151">Store</text>',
    '<path d="M136 100 H180 M300 100 H344" stroke="#9ca3af" stroke-width="2"/>',
    "</svg>",
  ].join("\n");
  store.seed({
    machine: null, title: "Release notes", kind: "markdown", projectId: "api-server", createdAtMs: nowMs - 50 * minute,
    // A home folder path, which a shared copy leaves out (e2e/artifacts-share-offline.spec.ts).
    texts: ["# Release notes\n\n- Faster first request\n- Fewer retries\n\nBuilt from /Users/demo/work/api-server on Monday.\n"],
  });
  store.seed({
    machine: null, title: "Request path", kind: "svg", projectId: "api-server", createdAtMs: nowMs - 30 * minute,
    texts: [svg("#6b7280", "Host"), svg("#2563eb", "Host + cache")],
  });
  store.seed({
    machine: null, title: "Weekly throughput", kind: "chart_json", projectId: "goat", createdAtMs: nowMs - 20 * minute,
    texts: [
      JSON.stringify({ type: "bar", title: "Turns per day", labels: ["Mon", "Tue", "Wed", "Thu", "Fri"], values: [42, 51, 47, 63, 58], unit: "turns" }),
      JSON.stringify({ type: "line", title: "Turns per day", labels: ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"], values: [42, 51, 47, 63, 58, 22, 19], unit: "turns" }),
    ],
  });
  store.seed({
    machine: null, title: "rateLimiter.ts", kind: "code", projectId: "api-server", createdAtMs: nowMs - 10 * minute,
    texts: [
      "export function allow(bucket: Bucket, now: number): boolean {\n  refill(bucket, now);\n  if (bucket.tokens < 1) return false;\n  bucket.tokens -= 1;\n  return true;\n}\n",
      "/** Token bucket: one token per request, refilled at rate per second up to capacity. */\nexport function allow(bucket: Bucket, now: number, cost = 1): boolean {\n  refill(bucket, now);\n  if (bucket.tokens < cost) return false;\n  bucket.tokens -= cost;\n  return true;\n}\n\nfunction refill(bucket: Bucket, now: number): void {\n  const elapsed = (now - bucket.at) / 1000;\n  bucket.tokens = Math.min(bucket.capacity, bucket.tokens + elapsed * bucket.rate);\n  bucket.at = now;\n}\n",
    ],
  });
}

export const DEMO_ARTIFACT_FLEET = [
  { nodeId: "fleet-a", name: "Atlas", delayMs: 150, artifacts: 2 },
  { nodeId: "fleet-b", name: "Birch", delayMs: 1300, artifacts: 1 },
  { nodeId: "fleet-c", name: "Cedar", delayMs: 600, artifacts: 0 },
  { nodeId: "fleet-d", name: "Dune", delayMs: 900, artifacts: 3 },
  { nodeId: "fleet-e", name: "Elm", delayMs: 400, artifacts: 0 },
  { nodeId: "fleet-f", name: "Fjord", delayMs: 1700, artifacts: 1 },
  { nodeId: "fleet-g", name: "Grove", delayMs: 1100, artifacts: 0, unreachable: true },
] as const;

export function seedDemoArtifactFleet(store: FakeArtifacts, nowMs: number) {
  seedDemoArtifacts(store, nowMs);
  for (const machine of DEMO_ARTIFACT_FLEET) {
    store.setMachineAnswer(machine.nodeId, { delayMs: machine.delayMs, unreachable: "unreachable" in machine && machine.unreachable });
    for (let i = 0; i < machine.artifacts; i += 1) {
      store.seed({
        machine: { nodeId: machine.nodeId, name: machine.name }, title: machine.name + " report " + String(i + 1), kind: "markdown",
        projectId: "goat", createdAtMs: nowMs - (i + 1) * 3_600_000, texts: ["# " + machine.name + " report " + String(i + 1) + "\n"],
      });
    }
  }
}

/** Artifacts of scene "artifacts-library": 100,000 here and a few on another machine. */
export const DEMO_LIBRARY_SIZE = 100_000;

const LIBRARY_WORDS: readonly (readonly [purpose: string, kinds: readonly string[], titles: readonly string[]])[] = [
  ["report", ["html", "markdown"], ["Weekly status", "Latency report", "Release results", "Usage summary", "Incident review"]],
  ["plan", ["markdown", "html"], ["Migration plan", "API design", "Rollout steps", "Quarter plan"]],
  ["design", ["html"], ["Settings mockup", "Card layout", "Empty state options"]],
  ["guide", ["markdown"], ["Release checklist", "Setup guide", "Runbook"]],
  ["visual", ["mermaid", "chart_json", "svg"], ["Request flow", "Signups by month", "Service map"]],
  ["code", ["code"], ["retry.ts", "parse_log.py", "schema.sql"]],
  ["app", ["html"], ["Price calculator", "Schedule helper"]],
  ["other", ["markdown", "html"], ["Notes", "Draft", "Scratch"]],
];

function libraryText(kind: string, title: string, n: number): string {
  if (kind === "chart_json") return JSON.stringify({ type: "bar", title, labels: Array.from({ length: 8 }, (_, i) => "W" + String(i + 1)), values: Array.from({ length: 8 }, (_, i) => 20 + ((n * 7 + i * 31) % 80)) });
  if (kind === "mermaid") return "flowchart LR\n  A[Client] --> B[Host] --> C[Store]\n";
  if (kind === "svg") return '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 60"><circle cx="30" cy="30" r="18"/></svg>';
  if (kind === "code") return "export async function run(limit = " + String(n % 90) + ") {\n  const rows = await load(limit);\n  return rows.map((row) => row.id);\n}\n";
  const body = "Finished work and open questions for this round. The slow part was the first request, the rest stayed inside the budget.";
  return kind === "html" ? "<!doctype html><html><head><title>" + title + "</title></head><body><h1>" + title + "</h1><p>" + body + "</p></body></html>" : "# " + title + "\n\n" + body + "\n";
}

export function seedDemoArtifactLibrary(store: FakeArtifacts, nowMs: number, size = DEMO_LIBRARY_SIZE) {
  const projects = ["api-server", "web-dashboard", "goat", "opencodex"];
  const add = (machine: MachineRef | null, n: number, createdAtMs: number) => {
    const [purpose, kinds, titles] = LIBRARY_WORDS[(n * 7 + (n >> 3)) % LIBRARY_WORDS.length] ?? ["other", ["markdown"], ["Notes"]];
    const kind = kinds[n % kinds.length] ?? "markdown";
    const title = (titles[(n >> 2) % titles.length] ?? "Notes") + " " + String(n + 1);
    store.seed({ machine, title, kind, purpose, projectId: projects[(n * n) % projects.length] ?? "goat", texts: [libraryText(kind, title, n)], createdAtMs });
  };
  for (let n = 0; n < size; n += 1) add(null, n, nowMs - (n + 1) * 11 * 60_000);
  for (let n = 0; n < 5; n += 1) add({ nodeId: "studio-node", name: "Mac Studio" }, n * 9 + 200_000, nowMs - (n + 1) * 47 * 60_000);
}

/** Scene "artifacts-partial" (e2e/artifacts-library.spec.ts): a small library with three machines that do not answer and
 * one too old for the library, which every read of the page then says. */
export function seedDemoArtifactPartial(store: FakeArtifacts, nowMs: number) {
  seedDemoArtifactLibrary(store, nowMs, 240);
  store.seed({ machine: { nodeId: "fleet-a", name: "Atlas" }, title: "Atlas report", kind: "markdown", projectId: "goat", createdAtMs: nowMs - 3_600_000, texts: ["# Atlas report\n"] });
  store.setMachineAnswer("fleet-a", { outdated: true });
  for (const nodeId of ["fleet-e", "fleet-f", "fleet-g"]) store.setMachineAnswer(nodeId, { delayMs: 400, unreachable: true });
}
