import { describe, expect, it } from "vite-plus/test";
import * as legacyGit from "@goat/shared/git";
import { userlessScpRemoteHost as legacyScp } from "@goat/shared/sourceControl";
import { canonicalRepositoryPath, normalizeGitRemoteUrl, parseGitRemoteRepository, userlessScpRemoteHost, builtInSourceControlDefinitions as pure, type SourceControlDefinition } from "@goat2/client/forge-definitions";
import { builtInSourceControlDefinitions as legacy } from "../../../source-control-definitions/src/registry.ts";

describe("forge extraction parity", () => {
  it.each(["https://github.com/A/B.git", "ssh://git@[::1]:2222/A/B.git", "git@gitlab.com:a/b", "git.cafe:a/b", "C:\\work\\repo", "garbage", "https://user:pass@example.com/a/b?x=1"])("matches git helpers for %s", (remote) => {
    expect(parseGitRemoteRepository(remote)).toEqual(legacyGit.parseGitRemoteRepository(remote));
    expect(parseGitRemoteRepository(remote, { keepGitSuffix: true })).toEqual(legacyGit.parseGitRemoteRepository(remote, { keepGitSuffix: true }));
    expect(normalizeGitRemoteUrl(remote)).toEqual(legacyGit.normalizeGitRemoteUrl(remote));
    expect(userlessScpRemoteHost(remote)).toEqual(legacyScp(remote));
    expect(canonicalRepositoryPath(remote)).toEqual(legacyGit.canonicalRepositoryPath(remote));
  });
  it("preserves every provider's metadata", () => {
    const metadata = (definition: SourceControlDefinition) => ({ kind: definition.kind, label: definition.label, terminology: definition.changeRequest, publicHost: definition.publicHost, actions: [...definition.changeRequestActions].sort(), icon: definition.icon });
    expect(pure.definitions.map(metadata)).toEqual(legacy.definitions.map(metadata));
  });
  it.each(["https://github.com/a/b/pull/1", "https://gitlab.com/a/b/-/merge_requests/2", "https://bitbucket.org/a/b/pull-requests/3", "https://codeberg.org/a/b/pulls/4", "https://git.cafe/a/b/pull/5", "https://dev.azure.com/o/p/_git/r/pullrequest/6", "https://cursor.com/codebase/a/b/pull/7", "garbage"])("matches registry for %s", (url) => {
    expect(pure.recognizeRemote(url)).toEqual(legacy.recognizeRemote(url));
    const a = pure.parseChangeRequestUrl(url); const b = legacy.parseChangeRequestUrl(url);
    expect(a?.definition.kind).toEqual(b?.definition.kind);
    expect(a?.link).toEqual(b?.link);
  });
});
