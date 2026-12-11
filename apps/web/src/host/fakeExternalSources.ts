import type { MemoryExternalSourceStatus } from "@goat2/contracts-rs";
import type { ClientFrame, CommandResult, FrameOf } from "./wire.ts";

type ExternalFrame = FrameOf<ClientFrame, "memory_external_sources" | "memory_external_source_add" | "memory_external_source_refresh" | "memory_external_source_remove">;
const emptySkipped = () => ({ tooLarge: 0, secret: 0, denied: 0, symlink: 0, unreadable: 0, forgotten: 0, truncated: false });
export class FakeExternalSources {
  private sources: MemoryExternalSourceStatus[] = [
    { id: "notes", label: "Notes", path: "/notes", addedAt: "2026-12-01T00:00:00Z", state: "ready", fileCount: 12, indexedBytes: 4096, skipped: emptySkipped(), lastIndexedAt: "2026-12-02T00:00:00Z" },
    { id: "missing", label: "Archive", path: "/archive", addedAt: "2026-12-01T00:00:00Z", state: "missing", fileCount: 0, indexedBytes: 0, skipped: emptySkipped() },
  ];
  handle(frame: ExternalFrame, now: string): Omit<CommandResult, "reqId"> {
    const error = (reason: string, message: string): Omit<CommandResult, "reqId"> => ({ type: "command_result", ok: false, error: { code: "invalid_request", reason, message, retryable: false } });
    if (frame.type === "memory_external_source_add") {
      if (!frame.path.startsWith("/")) return error("external_source_not_absolute", "Choose an absolute folder path.");
      if (this.sources.some((source) => source.path === frame.path)) return error("external_source_duplicate", "Folder already added.");
      if (this.sources.length >= 8) return error("external_source_limit", "Too many folders.");
      this.sources = [...this.sources, { id: `source-${this.sources.length + 1}`, label: frame.label || frame.path.split("/").filter(Boolean).at(-1) || "Folder", path: frame.path, addedAt: now, state: "ready", fileCount: 0, indexedBytes: 0, skipped: emptySkipped(), lastIndexedAt: now }];
    } else if (frame.type === "memory_external_source_remove" || frame.type === "memory_external_source_refresh") {
      if (!this.sources.some((source) => source.id === frame.sourceId)) return error("external_source_unknown", "Folder not found.");
      if (frame.type === "memory_external_source_remove") this.sources = this.sources.filter((source) => source.id !== frame.sourceId);
    }
    return { type: "command_result", ok: true, value: { memoryExternalSources: { sources: this.sources, supported: true } } };
  }
}
