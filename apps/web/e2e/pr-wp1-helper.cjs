const readline = require("node:readline");
const { appendFileSync } = require("node:fs");
const { homedir } = require("node:os");
const { join } = require("node:path");
const marker = join(homedir(), ".cache/goat2/scratch/pr-panel/wp1-browser/helper-events");
appendFileSync(marker, "started\n");
const rl = readline.createInterface({ input: process.stdin });
rl.on("line", (line) => {
  const frame = JSON.parse(line);
  appendFileSync(marker, `${frame.method}\n`);
  if (frame.method === "initialize") process.stdout.write(JSON.stringify({ id: frame.id, result: { protocol: 1, driver: "v1" } }) + "\n");
  else if (frame.method === "pr.list") {
    const failures = { unauthorized: "unauthenticated", forbidden: "forbidden", unavailable: "unavailable", limited: "rate_limited", oversize: "payload_too_large" };
    const code = failures[frame.params.query];
    if (code) {
      process.stdout.write(JSON.stringify({ id: frame.id, error: { code, message: "synthetic failure", ...(code === "rate_limited" ? { retryAt: 1900000000000 } : {}) } }) + "\n");
      return;
    }
    const { host, repository, scopeId } = frame.params;
    const summary = { host, repository, number: 77, title: "Browser fixture pull request", url: `https://${host}/${repository}/pull/77`, state: "open", headBranch: "feature", baseBranch: "main", isDraft: false, updatedAt: "2026-12-01T00:00:00Z", syncedAt: "2026-12-01T00:00:00Z" };
    if (frame.params.query === "malformed") summary.host = "wrong.example";
    if (frame.params.query === "canary") summary.title = frame.params.credential.value;
    process.stdout.write(JSON.stringify({ id: frame.id, result: { scopeId, host, repository, items: frame.params.query === "empty" ? [] : [summary], truncated: false, continues: false } }) + "\n");
  } else if (frame.method === "pr.get" && frame.params.number === 88) {
    const { host, repository, number } = frame.params;
    process.stdout.write(JSON.stringify({ id: frame.id, result: { host, repository, number, title: "Exact lookup fixture", url: `https://${host}/${repository}/pull/${number}`, state: "open", headBranch: "feature", baseBranch: "main", isDraft: false, updatedAt: "2026-12-01T00:00:00Z", syncedAt: "2026-12-01T00:00:00Z" } }) + "\n");
  } else if (frame.method === "shutdown" || frame.method === "cancel") process.stdout.write(JSON.stringify({ id: frame.id, result: {} }) + "\n");
  else process.stdout.write(JSON.stringify({ id: frame.id, error: { code: "unavailable", message: "Forge driver unavailable" } }) + "\n");
});
