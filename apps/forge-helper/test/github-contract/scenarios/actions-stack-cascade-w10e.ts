// Invoked by the Rust differential test; runs the helper's real git process boundary.
import { record } from "../record.ts";
import type { Scenario } from "../scenario.ts";

const [remote, encoded] = process.argv.slice(2);
if (!remote || !encoded) throw new Error("remote and layers required");
const layers = JSON.parse(encoded) as Array<{ number: number; headBranch: string; headSha: string }>;
const scenario: Scenario = {
  file: "unused", name: "real git differential", method: "pr.run_action",
  params: { cwd: "/synthetic", host: "github.com", repository: "acme/web", number: 3, action: "update-branch", stackNumber: 1, expectedStackHeads: layers.map(({ number, headSha }) => ({ number, headSha })) },
  answer: (request) => request.index === 0
    ? { body: [{ number: 1, url: "https://github.com/acme/web/stacks/1", base: "main", pull_requests: layers.map(({ number, headBranch, headSha }) => ({ number, state: "open", head: { ref: headBranch, sha: headSha } })) }] }
    : { body: { data: Object.fromEntries(layers.map((_, i) => [`_${i}_repository`, { pullRequest: { maintainerCanModify: false, headRepository: { viewerPermission: "WRITE" } } }])) } },
  process: (input, run) => run(input.command === "git" && input.args[0] === "remote" && input.args[1] === "add"
    ? { ...input, args: ["remote", "add", "origin", remote] } : input),
};
const fixture = await record(scenario);
if ((fixture.rpc as { error?: string }).error) throw new Error("helper cascade failed");
