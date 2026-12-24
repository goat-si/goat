// GOAT Artifacts P1-D: one-click "Save as artifact" for a live visual (LiveVisualFrame) or an html.render page
// (HtmlRenderDialog). It writes a new html artifact linked to the thread (and its project) on the machine that runs
// the thread, through artifact_create; a retry after a lost answer reuses the same request key, so it never writes twice.
// Shown only when that machine's host has artifacts (host_status.artifacts, remoteArtifacts for another machine).
import { useState } from "react";
import type { ScopedThreadRef } from "@goat2/contracts";
import { BookmarkIcon, CheckIcon } from "~/components/solar";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { findThreadCard } from "../../host/threadIdentity.ts";
import { useWebT } from "../../i18n/index.ts";
import { createArtifact, useArtifactsFeed } from "../../artifacts/api.ts";
import { rememberSavedArtifact } from "../../artifacts/savedArtifacts.ts";
import { usePanelThreadId } from "../../rightPanel/panelThreadContext.ts";
import { openArtifactWhereThePersonIs } from "./TurnArtifactCards.tsx";
import { Button } from "~/components/ui/button";
import { toastManager } from "~/components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";

/** Request keys by the whole request (thread, machine, project, title, kind and the text's digest), kept for the
 * session so a retried save of the same thing replays instead of writing again; anything else gets a new key. Without
 * crypto.subtle (an insecure origin) the digest is FNV-1a with the length: a collision makes the store answer
 * conflict for the other request, never a second write. */
const requestKeys = new Map<string, string>();

function fnv1a(text: string): string {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i += 1) { h ^= text.charCodeAt(i); h = Math.imul(h, 0x01000193) >>> 0; }
  return "fnv1a:" + text.length + ":" + h.toString(16);
}

async function digestOf(text: string): Promise<string> {
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) return fnv1a(text);
  const digest = await subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
}

async function requestKeyFor(identity: Record<string, string | null>, text: string): Promise<string> {
  const scope = JSON.stringify({ ...identity, digest: await digestOf(text) });
  let key = requestKeys.get(scope);
  if (!key) {
    key = "ui-save-" + (globalThis.crypto?.randomUUID?.() ?? String(Date.now()) + "-" + String(Math.random()).slice(2));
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
  /** What was saved (a live visual's id, a page's attachment id): the chip under it opens the saved artifact. */
  readonly sourceKey?: string | undefined;
}) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const feed = useArtifactsFeed(client);
  const [state, setState] = useState<"idle" | "saving" | "saved">("idle");
  const threadKey = props.threadRef ? String(props.threadRef.threadId) : null;
  const panelThreadId = usePanelThreadId(threadKey);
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
      const saved = answer.value;
      const target = { artifactId: saved.artifact.artifactId, machine, title: saved.artifact.title, version: saved.version.version };
      if (props.sourceKey !== undefined) {
        rememberSavedArtifact(threadKey, props.sourceKey, { ...target, kind: saved.artifact.kind });
      }
      toastManager.add({
        type: "success",
        title: t("artifacts.save.saved"),
        description: answer.value.artifact.title,
        actionProps: { children: t("artifacts.save.open"), onClick: () => { openArtifactWhereThePersonIs(target, panelThreadId); } },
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
