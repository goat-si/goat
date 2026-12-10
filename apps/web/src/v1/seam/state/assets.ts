import { effectiveThreadCwd } from "../../../host/threadCwd.ts";
import { threadKey, threadKeyParts } from "../../../host/threadIdentity.ts";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment.ts";
// Seam (lane F, wp7 / Wave 2C): replaces v1 apps/web/src/state/assets.ts @916b5cc.
// Wires assetEnvironment.createUrl through GOAT 2's host asset RPCs (`create_asset_url` / `workspace_asset_url`).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { AssetCreateUrlResult, AssetResource, EnvironmentId } from "@goat/contracts";
import * as Cause from "effect/Cause";
import { Atom, AsyncResult } from "effect/reactivity";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { activeTimelineThreadAtom, timelineHostAtom } from "../goat2/timeline/hostItems.ts";
import { mintAssetResourceUrl, revokeMintedBlobUrl } from "../goat2/timeline/assetUrl.ts";

interface AssetCreateTarget {
  readonly environmentId: EnvironmentId;
  readonly input: {
    readonly resource: AssetResource;
    readonly threadId?: string | null;
    readonly cwd?: string | null;
  };
}

const createUrl = Atom.family((target: AssetCreateTarget) =>
  Atom.make((get): AsyncResult.AsyncResult<AssetCreateUrlResult, Error> => {
    const client = appAtomRegistry.get(timelineHostAtom);
    if (!client) {
      return AsyncResult.failure(Cause.fail(new Error("Not connected to the host.")));
    }
    const resource = target.input.resource;
    const activeScope = appAtomRegistry.get(activeTimelineThreadAtom);
    const threadId =
      target.input.threadId ??
      ("threadId" in resource && typeof resource.threadId === "string" ? resource.threadId : null) ??
      activeScope.threadId;
    const scopedThreadId = threadId && !threadKeyParts(threadId) && target.environmentId !== GOAT2_ENVIRONMENT_ID
      ? threadKey(threadId, { nodeId: target.environmentId }) : threadId;
    const cardCwd = scopedThreadId ? effectiveThreadCwd(client.getSnapshot().state.cards[scopedThreadId]) : null;
    const cwd = target.input.cwd ?? (resource._tag === "draft-workspace-file" ? resource.cwd : cardCwd ?? activeScope.cwd);
    let cancelled = false;
    let mintedBlobUrl: string | null = null;
    get.addFinalizer(() => {
      cancelled = true;
      revokeMintedBlobUrl(mintedBlobUrl);
      mintedBlobUrl = null;
    });
    void mintAssetResourceUrl(client, resource, { threadId: scopedThreadId, cwd }).then(
      (minted) => {
        if (cancelled) {
          revokeMintedBlobUrl(minted?.url);
          return;
        }
        if (minted === null) {
          get.setSelf(AsyncResult.failure(Cause.fail(new Error("Asset is unavailable."))));
          return;
        }
        mintedBlobUrl = minted.url;
        get.setSelf(
          AsyncResult.success({
            relativeUrl: minted.url,
            expiresAt: minted.expiresAt,
          } as AssetCreateUrlResult),
        );
      },
      (error: unknown) => {
        if (!cancelled) {
          get.setSelf(AsyncResult.failure(Cause.fail(error instanceof Error ? error : new Error(String(error)))));
        }
      },
    );
    return AsyncResult.initial(true);
  }),
);

export const assetEnvironment = { createUrl } as const;
