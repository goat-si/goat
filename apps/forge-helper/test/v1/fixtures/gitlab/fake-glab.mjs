#!/usr/bin/env node
import { readFileSync, appendFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import http from "node:http";

const folder = dirname(fileURLToPath(import.meta.url));
const config = JSON.parse(readFileSync(join(folder, "config.json"), "utf8"));
const args = process.argv.slice(2);
if (args[0] === "--version") { console.log("glab version 9.9.9"); }
else if (args[0] === "config") {
  if (config.mode === "failure") process.exitCode = 1;
} else if (args[0] === "auth") {
  appendFileSync(join(folder, "calls.jsonl"), JSON.stringify({ args, token: process.env.GITLAB_TOKEN, host: process.env.GITLAB_HOST, cwd: process.cwd(), ceiling: process.env.GIT_CEILING_DIRECTORIES }) + "\n");
  if (config.expired || !config.cliToken) { console.error("invalid_grant"); process.exitCode = 1; }
  else console.log(config.cliToken);
} else if (args[0] === "api" && process.env.GITLAB_TOKEN?.startsWith("goat-probe-")) {
  const host = args[args.indexOf("--hostname") + 1];
  const token = config.mode === "indeterminate" ? "" : process.env.GITLAB_TOKEN;
  const method = args.includes("POST") ? "POST" : "GET";
  const request = http.request(`http://${host}/api/v4/${args[1]}`, { method, headers: { authorization: `Bearer ${token}` } }, (response) => {
    appendFileSync(join(folder, "probes.jsonl"), JSON.stringify({ method, status: response.statusCode }) + "\n");
    response.resume();
    response.on("end", () => {
      if (config.mode !== "leak" && config.mode !== "follow-clean") return;
      const headers = config.mode === "leak" ? { authorization: `Bearer ${token}` } : {};
      http.get(response.headers.location, { headers }, (next) => next.resume()).on("error", () => { process.exitCode = 1; });
    });
  });
  request.on("error", () => { process.exitCode = 1; });
  request.end(method === "POST" ? "{}" : undefined);
} else if (args[0] === "api") {
  let stdin = "";
  for await (const chunk of process.stdin) stdin += chunk;
  appendFileSync(join(folder, "calls.jsonl"), JSON.stringify({ args, token: process.env.GITLAB_TOKEN, access: process.env.GITLAB_ACCESS_TOKEN, oauth: process.env.OAUTH_TOKEN, host: process.env.GITLAB_HOST, stdin, pid: process.pid, home: process.env.HOME, ambient: process.env.GOAT_TEST_CANARY, cwd: process.cwd(), ceiling: process.env.GIT_CEILING_DIRECTORIES }) + "\n");
  if (config.stall && args[1].includes("merge_requests/")) await new Promise((done) => setTimeout(done, 30_000));
  if (config.expired) { console.error("invalid_grant: synthetic provider output"); process.exitCode = 1; }
  else if (args[1] === "user") console.log(JSON.stringify({ username: "alice" }));
  else if (args[1] === "graphql") console.log(JSON.stringify({ data: { project: null } }));
  else if (args[1].includes("/merge_requests/7/diffs?") && config.diffFiles) {
    // A paged diff of config.diffFiles files, config.diffBytes of diff text each, honoring per_page and page.
    const query = new URLSearchParams(args[1].split("?")[1]);
    const size = Number(query.get("per_page")), page = Number(query.get("page"));
    const files = [];
    for (let index = (page - 1) * size; index < Math.min(page * size, config.diffFiles); index++) {
      const name = `src/file-${index}.ts`;
      files.push({ old_path: name, new_path: name, diff: "@@ -1 +1 @@\n-old\n+" + "x".repeat(config.diffBytes) + "\n" });
    }
    const text = JSON.stringify(files);
    // invalidUtf8: page 2 of a split page carries one byte that is not UTF-8, inside a diff body.
    const at = text.indexOf("xxxx") + 2;
    if (config.invalidUtf8 && size < 30 && page === 2) process.stdout.write(Buffer.concat([Buffer.from(text.slice(0, at)), Buffer.from([0xff]), Buffer.from(text.slice(at))]));
    else process.stdout.write(text);
  }
  else if (args[1].includes("/merge_requests/7/diffs?")) console.log(JSON.stringify([{ old_path: "src/a.ts", new_path: "src/a.ts", diff: "@@ -1 +1 @@\n-old\n+new\n" }]));
  else if (args[1].includes("/bridges")) console.log("[]");
  else if (!args[1].includes("merge_requests/")) console.log(JSON.stringify({ id: config.projectId ?? 123, merge_method: "merge", squash_option: "always" }));
  else {
    const record = { iid: 7, title: `Title ${process.env.GITLAB_TOKEN === "synthetic-A" ? "A" : "B"}`, web_url: "https://git.example.test:8443/team/repo/-/merge_requests/7", description: "A description", author: { username: "author", name: "Author", avatar_url: null }, source_branch: "feature", target_branch: "main", state: "opened", draft: false, sha: "abc123", created_at: "2026-07-01T00:00:00Z", updated_at: "2026-07-02T00:00:00Z", reviewers: [{ id: 1, username: "reviewer", name: null, avatar_url: null }], labels: [] };
    if (typeof config.autoMerge === "boolean") { record.auto_merge_enabled = config.autoMerge; record.squash_on_merge = true; }
    if (typeof config.canMerge === "boolean") record.user = { can_merge: config.canMerge };
    if (config.pipeline) record.head_pipeline = { id: 11, project_id: 123, status: "running", web_url: "https://git.example.test:8443/team/repo/-/pipelines/11" };
    if (config.mismatch === "host") record.web_url = "https://other.test/team/repo/-/merge_requests/7";
    if (config.mismatch === "repository") record.web_url = "https://git.example.test:8443/team/other/-/merge_requests/7";
    if (config.mismatch === "number") record.web_url = "https://git.example.test:8443/team/repo/-/merge_requests/8";
    if (config.mismatch === "record") record.iid = 8;
    if (config.echo === "title") record.title = `echo ${process.env.GITLAB_TOKEN}`;
    if (config.echo === "body") record.description = `echo ${process.env.GITLAB_TOKEN}`;
    if (config.echo === "url") record.web_url = `https://example.test/${process.env.GITLAB_TOKEN}`;
    let text = JSON.stringify(record);
    if (config.rawBytes) {
      const prefix = text.slice(0, -1) + ',"padding":"';
      text = prefix + "x".repeat(config.rawBytes - Buffer.byteLength(prefix) - 2) + '"}';
    }
    process.stdout.write(text);
  }
} else { process.exitCode = 2; }
