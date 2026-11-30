// Trusted raw-wire fixture deliberately bypasses helper response validation.
import { createInterface } from "node:readline";
import { existsSync, readFileSync, writeFileSync } from "node:fs";

const modeIndex = process.argv.indexOf("--mode");
const modes = (modeIndex < 0 ? "valid" : (process.argv[modeIndex + 1] ?? "valid")).split(",");
const stateIndex = process.argv.indexOf("--state-file");
const stateFile = stateIndex < 0 ? undefined : process.argv[stateIndex + 1];
let getCount = stateFile !== undefined && existsSync(stateFile) ? Number(readFileSync(stateFile, "utf8")) : 0;
const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
input.on("line", (line) => {
  const frame = JSON.parse(line) as { id: number; method: string; params?: Record<string, unknown> };
  if (frame.method === "initialize") {
    process.stdout.write(`${JSON.stringify({ id: frame.id, result: { protocol: 1, driver: "fake" } })}\n`);
  } else if (frame.method === "pr.get" || frame.method === "pr.detail" || frame.method === "forge.providers") {
    const params = frame.params ?? {};
    const summary: Record<string, unknown> = {
      host: params.host, repository: params.repository, number: params.number, url: "https://example.test/pr",
      state: "open", title: "fixture", headBranch: "feature", baseBranch: "main", isDraft: false,
      updatedAt: null, syncedAt: "2026-01-01T00:00:00Z",
      author: { login: "fixture", name: null, avatarUrl: null },
    };
    const mode = modes[Math.min(getCount++, modes.length - 1)];
    if (stateFile !== undefined) writeFileSync(stateFile, String(getCount));
    if (mode === "payload_too_large" || mode === "origin_viewer_unavailable" || mode === "unknown_error") {
      process.stdout.write(`${JSON.stringify({ id: frame.id, error: { code: mode, message: "untrusted fixture message" } })}\n`); return;
    }
    if (frame.method === "pr.detail" || frame.method === "forge.providers") {
      let result: unknown = frame.method === "pr.detail"
        ? { summary, body: "body", checks: [{ name: "build", status: "success", description: null, url: null }] }
        : [{ kind: "github", label: "GitHub", status: "available", version: null, installHint: "Install", detail: null,
            auth: { status: "unknown", account: null, host: null, detail: null } }];
      const credential = params.credential as { value?: string } | undefined;
      if (mode === "detail_canary_body") result = { summary, body: credential?.value };
      else if (mode === "detail_canary_url") result = { summary: { ...summary, url: `https://example.test/${credential?.value}` } };
      else if (mode === "status_canary") result = [{ kind: "github", label: credential?.value, status: "available", version: null, installHint: "Install", detail: null,
        auth: { status: "unknown", account: null, host: null, detail: null } }];
      else if (mode === "detail_null") result = { summary, body: null };
      else if (mode === "detail_bad_check") result = { summary, checks: [{ name: "build", status: "nope", description: null, url: null }] };
      else if (mode === "detail_wrong_identity") result = { summary: { ...summary, number: Number(params.number) + 1 } };
      else if (mode === "status_unknown_account") result = [{ kind: "github", label: "GitHub", status: "available", version: null, installHint: "Install", detail: null,
        auth: { status: "unknown", account: "not-verified", host: null, detail: null } }];
      else if (mode === "status_missing_nullable") result = [{ kind: "github", label: "GitHub", status: "available", installHint: "Install", detail: null,
        auth: { status: "unknown", account: null, host: null, detail: null } }];
      else if (mode === "status_extra") result = [{ kind: "github", label: "GitHub", status: "available", version: null, installHint: "Install", detail: null, extra: true,
        auth: { status: "unknown", account: null, host: null, detail: null } }];
      process.stdout.write(`${JSON.stringify({ id: frame.id, result })}\n`); return;
    }
    switch (mode) {
      case "malformed_json": process.stdout.write('{"id":\n'); return;
      case "invalid_utf8": process.stdout.write(Buffer.from([0xff, 0x0a])); return;
      case "oversized": process.stdout.write(Buffer.concat([Buffer.alloc(1_048_577, 0x78), Buffer.from("\n")])); return;
      case "unknown_envelope": process.stdout.write(`${JSON.stringify({ id: frame.id, result: summary, extra: true })}\n`); return;
      case "wrong_id": process.stdout.write(`${JSON.stringify({ id: frame.id + 100, result: summary })}\n`); return;
      case "wrong_identity": summary.number = Number(params.number) + 1; break;
      case "missing_updated_at": delete summary.updatedAt; break;
      case "null_author": summary.author = null; break;
      case "unknown_field": summary.unknown = "canary"; break;
      case "invalid_author": summary.author = { login: "fixture", name: null }; break;
      case "unknown_author": summary.author = { login: "fixture", name: null, avatarUrl: null, extra: 1 }; break;
      case "count_negative": summary.additions = -1; break;
      case "count_fractional": summary.additions = 0.5; break;
      case "count_overflow": summary.additions = 4_294_967_296; break;
      case "count_max": summary.additions = 4_294_967_295; break;
      case "null_count": summary.additions = null; break;
      case "missing_title": delete summary.title; break;
      case "valid": break;
      default: throw new Error("Unknown raw fixture mode");
    }
    process.stdout.write(`${JSON.stringify({ id: frame.id, result: summary })}\n`);
  } else if (frame.method === "cancel" || frame.method === "shutdown") {
    process.stdout.write(`${JSON.stringify({ id: frame.id, result: {} })}\n`);
    if (frame.method === "shutdown") input.close();
  }
});
