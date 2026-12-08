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

/** Request keys by the whole request (thread, machine, project, title, kind and the text's SHA-256), kept for the
 * session so a retried save of the same thing replays instead of writing again; anything else gets a new key. */
const requestKeys = new Map<string, string>();

async function requestKeyFor(identity: Record<string, string | null>, text: string): Promise<string> {
  const fresh = () => "ui-save-" + (globalThis.crypto?.randomUUID?.() ?? String(Date.now()) + "-" + String(Math.random()).slice(2));
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) return fresh();
  const digest = await subtle.digest("SHA-256", new TextEncoder().encode(text));
  const hex = Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
  const scope = JSON.stringify({ ...identity, sha256: hex });
  let key = requestKeys.get(scope);
  if (!key) {
    key = fresh();
    requestKeys.set(scope, key);
  }
  return key;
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
      const input = {
        title: props.title.trim() || t("artifacts.save.untitled"),
        kind: "html",
        text,
        threadId: card?.id ?? threadKey,
        projectId: card?.projectId ?? null,
        machine,
      };
      const key = await requestKeyFor({ threadId: input.threadId, machine: machine?.nodeId ?? null, projectId: input.projectId, title: input.title, kind: input.kind }, text);
      const answer = await createArtifact(client, input, key);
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
