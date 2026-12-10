import * as AzureDevOps from "@goat/source-control-azure-devops/shared/definition";
import * as Bitbucket from "@goat/source-control-bitbucket/shared/definition";
import { makeSourceControlDefinitionRegistry } from "@goat/source-control-core/shared/definition";
import * as CursorOrigin from "@goat/source-control-cursor-origin/shared/definition";
import * as Forgejo from "@goat/source-control-forgejo/shared/definition";
import * as GitCafe from "@goat/source-control-gitcafe/shared/definition";
import * as GitHub from "@goat/source-control-github/shared/definition";
import * as GitLab from "@goat/source-control-gitlab/shared/definition";

export { canonicalizePullRequestUrl as canonicalizeGitCafePullRequestUrl } from "@goat/source-control-gitcafe/shared/definition";

/**
 * GitHub comes first to preserve the client default for repositories with an unknown host.
 * GitCafe and Cursor Origin claim URLs first because GitHub and Forgejo accept the same routes on
 * any hostname.
 * Remote recognition needs its own order because host labels can overlap (`gitea.github.example`).
 */
import { claimChangeRequestUrlsFirst, recognizeRemotesIn } from "@goat2/client/forge-definitions";
import { brandForgeValue } from "@goat/source-control-core/shared/definition";
import type { SourceControlDefinition } from "@goat/source-control-core/shared/definition";

export const builtInSourceControlDefinitions = makeSourceControlDefinitionRegistry<SourceControlDefinition>(
  [GitHub.definition, CursorOrigin.definition, GitLab.definition, GitCafe.definition, Forgejo.definition, Bitbucket.definition, AzureDevOps.definition],
  { claimChangeRequestUrlsFirst: brandForgeValue<SourceControlDefinition["kind"][]>(claimChangeRequestUrlsFirst), recognizeRemotesIn: brandForgeValue<SourceControlDefinition["kind"][]>(recognizeRemotesIn) },
);
