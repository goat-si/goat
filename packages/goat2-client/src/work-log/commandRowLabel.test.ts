import { describe, expect, it } from "vitest";

import { parseCommandRowLabel } from "./commandRowLabel.ts";

describe("parseCommandRowLabel", () => {
  it.each([
    ['/bin/zsh -lc "pnpm test"', { command: "pnpm test", directory: null }],
    ["/bin/bash -lc 'git status --short'", { command: "git status --short", directory: null }],
    ['/bin/zsh -lc "bash -c \'cargo check\'"', { command: "cargo check", directory: null }],
    ['pwsh -NoProfile -c "npm test"', { command: "npm test", directory: null }],
  ])("strips shell wrappers cleanly: %s", (input, expected) => {
    expect(parseCommandRowLabel(input)).toEqual(expected);
  });

  it.each([
    ["set -e; pnpm test", { command: "pnpm test", directory: null }],
    ["set -euo pipefail\ngit status", { command: "git status", directory: null }],
    ['/bin/zsh -lc "set -euo pipefail && git diff --stat"', { command: "git diff --stat", directory: null }],
    ['/bin/bash -lc "set -e; set -o pipefail; cargo test -p goat2-host"', { command: "cargo test -p goat2-host", directory: null }],
    ["setopt pipefail; pnpm build", { command: "pnpm build", directory: null }],
  ])("strips leading shell safety flags: %s", (input, expected) => {
    expect(parseCommandRowLabel(input)).toEqual(expected);
  });

  it.each([
    ["cd apps/web && pnpm typecheck", { command: "pnpm typecheck", directory: "apps/web" }],
    ['/bin/zsh -lc "set -euo pipefail && cd /repo/apps/web && pnpm test"', { command: "pnpm test", directory: "/repo/apps/web" }],
    ["/bin/bash -lc 'cd \"packages/my pkg\" && vitest run'", { command: "vitest run", directory: "packages/my pkg" }],
    ["cd apps/web && set -e && pnpm build", { command: "pnpm build", directory: "apps/web" }],
    ["cd packages/a; pnpm lint", { command: "pnpm lint", directory: "packages/a" }],
    ["cd apps/web\npnpm test", { command: "pnpm test", directory: "apps/web" }],
    ["cd apps && cd web && pnpm test", { command: "pnpm test", directory: "apps/web" }],
  ])("moves leading static cd into directory metadata: %s", (input, expected) => {
    expect(parseCommandRowLabel(input)).toEqual(expected);
  });

  it.each([
    ["set -e", { command: "set -e", directory: null }],
    ["set -euo pipefail", { command: "set -euo pipefail", directory: null }],
    ["set -- foo bar; echo $1", { command: "set -- foo bar; echo $1", directory: null }],
    ["cd apps/web", { command: "cd apps/web", directory: null }],
    ["cd - && ls", { command: "cd - && ls", directory: null }],
    ["cd apps/web || ls", { command: "cd apps/web || ls", directory: null }],
    ["cd $(mktemp -d) && ls", { command: "cd $(mktemp -d) && ls", directory: null }],
    ["cd ${DIR} && ls", { command: "cd ${DIR} && ls", directory: null }],
    [
      "cd /tmp <<EOF && pnpm test\nnot-a-command\nEOF",
      { command: "cd /tmp <<EOF && pnpm test not-a-command EOF", directory: null },
    ],
  ])("preserves non-static cd, positional set, and lone guard statements: %s", (input, expected) => {
    expect(parseCommandRowLabel(input)).toEqual(expected);
  });

  it("keeps broken-quote redacted shell wrappers intact", () => {
    const redacted = `/bin/zsh -lc "python3 -c 'token=[REDACTED_SECRET]"apiToken\\"]; print(token)'"`;
    expect(parseCommandRowLabel(redacted)).toEqual({ command: redacted, directory: null });
  });
});
