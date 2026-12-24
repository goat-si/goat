// Seam (lane F, wp7 / message markdown, updated FA-P1-5): replaces v1 apps/web/src/state/preview.ts @916b5cc.
// Routes previewEnvironment.open into GOAT 2's built-in right-panel browser via openUrlInPreview.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { EnvironmentId, ThreadId, type ScopedThreadRef } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import type { AtomCommand } from "~/lib/atomCommands.ts";
import {
  BrowserPreviewUnavailableError,
  openUrlInPreview,
} from "../browser/openFileInPreview";
import "../i18n/groups/surfaceView.ts";
import { webT } from "../i18n/index.ts";

interface PreviewOpenPayload {
  readonly environmentId?: EnvironmentId | string;
  readonly threadRef?: ScopedThreadRef | null;
  readonly url?: string;
  readonly background?: boolean;
  readonly input?: {
    readonly threadId?: ThreadId | string;
    readonly url?: string;
    readonly background?: boolean;
  };
}

function resolveOpenArgs(payload: unknown): {
  readonly threadRef: ScopedThreadRef | null;
  readonly url: string | undefined;
  readonly background: boolean | undefined;
} {
  if (typeof payload !== "object" || payload === null) {
    return { threadRef: null, url: undefined, background: undefined };
  }
  const raw = payload as PreviewOpenPayload;
  const inner = raw.input;
  const url = typeof inner?.url === "string" ? inner.url : typeof raw.url === "string" ? raw.url : undefined;
  const background =
    typeof inner?.background === "boolean"
      ? inner.background
      : typeof raw.background === "boolean"
        ? raw.background
        : undefined;
  if (raw.threadRef) {
    return { threadRef: raw.threadRef, url, background };
  }
  const envId = typeof raw.environmentId === "string" && raw.environmentId.length > 0 ? raw.environmentId : null;
  const tid = typeof inner?.threadId === "string" && inner.threadId.length > 0 ? inner.threadId : null;
  const threadRef = envId && tid ? scopeThreadRef(EnvironmentId.make(envId), ThreadId.make(tid)) : null;
  return { threadRef, url, background };
}

export const previewEnvironment: {
  readonly open: AtomCommand<PreviewOpenPayload, void, BrowserPreviewUnavailableError>;
} = {
  open: {
    label: "previewEnvironment:open",
    run: async (payload) => {
      const { threadRef, url, background } = resolveOpenArgs(payload);
      if (!threadRef || !url) {
        return AsyncResult.failure(
          Cause.fail(
            new BrowserPreviewUnavailableError({
              message: webT("surfaceView.browserNeedsUrl"),
            }),
          ),
        );
      }
      return openUrlInPreview({
        threadRef,
        url,
        ...(background !== undefined ? { background } : {}),
      });
    },
  },
};
