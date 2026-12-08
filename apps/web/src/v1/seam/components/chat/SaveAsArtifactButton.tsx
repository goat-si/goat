// GOAT Artifacts P1-D: one-click "Save as artifact" for a live visual (LiveVisualFrame) or an html.render page
// (HtmlRenderDialog). It writes a new html artifact linked to the thread (and its project) on the machine that runs
// the thread, through artifact_create; a retry after a lost answer reuses the same request key, so it never writes twice.
// Shown only when that machine's host has artifacts (host_status.artifacts, remoteArtifacts for another machine).
import { useState } from "react";
import type { ScopedThreadRef } from "@goat/contracts";
import { BookmarkIcon, CheckIcon } from "~/components/solar";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { findThreadCard } from "../../../../host/threadIdentity.ts";
import { useWebT } from "../../../../i18n/index.ts";
import { createArtifact, useArtifactsFeed } from "../../../../artifacts/api.ts";
import { openInArtifacts } from "../../../../artifacts/navigation.ts";
import { Button } from "~/components/ui/button";
import { toastManager } from "~/components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";

/** Request keys by thread and content, kept for the session so a retried save replays instead of writing again. */
const requestKeys = new Map<string, string>();

function requestKeyFor(scope: string): string {
  let key = requestKeys.get(scope);
  if (!key) {
    key = "ui-save-" + (globalThis.crypto?.randomUUID?.() ?? String(Date.now()) + "-" + String(Math.random()).slice(2));
    requestKeys.set(scope, key);
  }
  return key;
}

function contentScope(threadId: string, text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i += 1) { h ^= text.charCodeAt(i); h = Math.imul(h, 0x01000193) >>> 0; }
  return threadId + ":" + text.length + ":" + h.toString(16);
}

export function SaveAsArtifactButton(props: {
  readonly threadRef: ScopedThreadRef | undefined;
  readonly title: string;
  /** The document to save (a live visual made standalone, or the page's text). */
  readonly load: () => Promise<string>;
  readonly size?: "icon-xs" | "icon-sm";
}) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const feed = useArtifactsFeed(client);
  const [state, setState] = useState<"idle" | "saving" | "saved">("idle");
  const threadKey = props.threadRef ? String(props.threadRef.threadId) : null;
  const card = client && threadKey ? findThreadCard(client.getSnapshot().state.cards, threadKey) : null;
  const machine = card?.machine ?? null;
  if (!client || !threadKey || !feed.available || (machine !== null && !feed.remote)) return null;

  const save = async () => {
    if (state === "saving") return;
    setState("saving");
    try {
      const text = await props.load();
      const answer = await createArtifact(client, {
        title: props.title.trim() || t("artifacts.save.untitled"),
        kind: "html",
        text,
        threadId: card?.id ?? threadKey,
        projectId: card?.projectId ?? null,
        machine,
      }, requestKeyFor(contentScope(threadKey, text)));
      if (!answer.ok) {
        setState("idle");
        toastManager.add({ type: "error", title: t("artifacts.save.failed", { reason: answer.message }) });
        return;
      }
      setState("saved");
      const target = { artifactId: answer.value.artifact.artifactId, machine };
      toastManager.add({
        type: "success",
        title: t("artifacts.save.saved"),
        description: answer.value.artifact.title,
        actionProps: { children: t("artifacts.viewer.openInArtifacts"), onClick: () => { openInArtifacts(target); } },
      });
    } catch (cause) {
      setState("idle");
      toastManager.add({ type: "error", title: t("artifacts.save.failed", { reason: cause instanceof Error ? cause.message : String(cause) }) });
    }
  };

  const label = state === "saving" ? t("artifacts.save.saving") : state === "saved" ? t("artifacts.save.saved") : t("artifacts.save.button");
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            aria-label={label}
            data-save-artifact={state}
            size={props.size ?? "icon-xs"}
            variant="ghost"
            className="text-muted-foreground hover:text-foreground"
            disabled={state === "saving"}
            onClick={() => void save()}
          />
        }
      >
        {state === "saved" ? <CheckIcon className="size-3.5" /> : <BookmarkIcon className="size-3.5" />}
      </TooltipTrigger>
      <TooltipPopup side="left">{label}</TooltipPopup>
    </Tooltip>
  );
}
