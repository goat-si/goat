import { makeSourceControlDefinitionRegistry } from "./definition.ts";
import { definition as github } from "./github/definition.ts";
import { definition as gitlab } from "./gitlab/definition.ts";
import { definition as bitbucket } from "./bitbucket/definition.ts";
import { definition as forgejo } from "./forgejo/definition.ts";
import { definition as gitcafe } from "./gitcafe/definition.ts";
import { definition as azure } from "./azure-devops/definition.ts";
import { definition as cursor } from "./cursor-origin/definition.ts";

export { canonicalizePullRequestUrl as canonicalizeGitCafePullRequestUrl } from "./gitcafe/definition.ts";
export const claimChangeRequestUrlsFirst = [gitcafe.kind, cursor.kind];
export const recognizeRemotesIn = [gitcafe.kind, cursor.kind, forgejo.kind, github.kind, gitlab.kind, azure.kind, bitbucket.kind];
export const builtInSourceControlDefinitions = makeSourceControlDefinitionRegistry(
  [github, cursor, gitlab, gitcafe, forgejo, bitbucket, azure],
  { claimChangeRequestUrlsFirst, recognizeRemotesIn },
);
