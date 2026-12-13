import { useWebT } from "../../i18n/index";
// Seam (G20) for v1 apps/web/src/components/pullRequest/LinkPullRequestDialog.tsx @916b5ccc1b2 (docs/PROVENANCE.md).
// Same dialog, copy and validation as v1; GOAT 2 differences: a module store replaces v1's atom, the thread's
// repository for a bare number comes from the host's pull_request_list for the thread's directory (GOAT 2 projects
// carry no repositoryIdentity), and the link goes through the host's link_thread_pull_request (usePullRequestLinking).
import type { ScopedThreadRef } from "@goat2/contracts";
import { resolveLinkPullRequestInput } from "@goat2/client/runtime/pullRequestLinkInput";
import { builtInSourceControlDefinitions } from "@goat2/client/forge-definitions";
import { useEffect, useId, useRef, useState, useSyncExternalStore } from "react";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { effectiveThreadCwd } from "../../host/threadCwd.ts";
import { findThreadCard } from "../../host/threadIdentity.ts";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../ui/dialog";
import { Input } from "../ui/input";
import { useForgePort } from "../../forge/forgePort.ts";
import { usePalettePort } from "../../palette/palettePort.ts";
import { usePullRequestLinking } from "../../hooks/usePullRequestLinking.ts";

// Hosted next to the command palette so it survives palette dismissal (v1 hosts it in ChatView).
let openThreadRef: ScopedThreadRef | null = null;
const listeners = new Set<() => void>();

function setOpenThreadRef(next: ScopedThreadRef | null): void {
  openThreadRef = next;
  for (const listener of Array.from(listeners)) listener();
}

function subscribeOpenThreadRef(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function openLinkPullRequestDialog(threadRef: ScopedThreadRef): void {
  setOpenThreadRef(threadRef);
}

type ChangeRequestTerminology = NonNullable<ReturnType<typeof builtInSourceControlDefinitions.findByPublicHost>>["changeRequest"];

interface LinkProject {
  readonly host: string;
  readonly repository: string;
  readonly terminology: ChangeRequestTerminology;
  readonly webUrl: (number: number) => string | null;
}

/** v1 pullRequestLinkProject, built from the host's answer for the thread's directory instead of a repository identity. */
function linkProjectFor(host: string, repository: string): LinkProject | null {
  if (host.trim().length === 0 || repository.trim().length === 0) return null;
  const definition = builtInSourceControlDefinitions.findByPublicHost(host);
  if (!definition) return null;
  return {
    host,
    repository,
    terminology: definition.changeRequest,
    webUrl: (number) => definition.changeRequestUrl({ host, repository, number }),
  };
}

export function LinkPullRequestDialogHost() {
  const threadRef = useSyncExternalStore(subscribeOpenThreadRef, () => openThreadRef, () => null);
  const client = useOptionalHostClient();
  const { enabled } = useForgePort(client);
  const palettePort = usePalettePort();
  if (threadRef === null || !enabled) return null;
  const card =
    palettePort?.cards()[threadRef.threadId] ??
    (client ? findThreadCard(client.getSnapshot().state.cards, threadRef.threadId) : undefined);
  return (
    <LinkPullRequestDialog
      open
      threadRef={threadRef}
      cwd={card ? effectiveThreadCwd(card) || null : null}
      onOpenChange={(open) => {
        if (!open) setOpenThreadRef(null);
      }}
    />
  );
}

interface LinkPullRequestDialogProps {
  open: boolean;
  threadRef: ScopedThreadRef;
  cwd: string | null;
  onOpenChange: (open: boolean) => void;
}

function LinkPullRequestDialog({ open, threadRef, cwd, onOpenChange }: LinkPullRequestDialogProps) {
  const t = useWebT();
  const inputId = useId();
  const submittingRef = useRef(false);
  const [reference, setReference] = useState("");
  const [dirty, setDirty] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  const [ownProject, setOwnProject] = useState<{ readonly key: string; readonly project: LinkProject | null }>({
    key: "",
    project: null,
  });
  const linking = usePullRequestLinking(threadRef.environmentId);
  const { port } = useForgePort(useOptionalHostClient());
  const projectKey = JSON.stringify([threadRef.threadId, cwd]);

  // ratchet-allow react-effect-hooks -- asks the host once per thread directory which repository a bare PR number belongs to
  useEffect(() => {
    if (!open || cwd === null || !port.listPullRequests) return;
    let cancelled = false;
    void port
      .listPullRequests({ cwd, threadId: threadRef.threadId, state: "all", involvement: "all", limit: 1 })
      .then((page) => {
        if (!cancelled) setOwnProject({ key: projectKey, project: linkProjectFor(page.host, page.repository) });
      })
      .catch(() => {
        if (!cancelled) setOwnProject({ key: projectKey, project: null });
      });
    return () => {
      cancelled = true;
    };
  }, [open, cwd, port, projectKey, threadRef.threadId]);

  const resolved = resolveLinkPullRequestInput({
    reference,
    project: ownProject.key === projectKey ? ownProject.project : null,
    hasProject: (link) => linking.canLink(link.url),
  });

  const submit = async () => {
    if (submittingRef.current) return;
    setDirty(true);
    if (resolved === null || "error" in resolved) return;
    submittingRef.current = true;
    setSubmitError(null);
    setPending(true);
    let linked = false;
    try {
      linked = await linking.changeLink(threadRef, resolved.link.url, true);
    } catch (error) {
      setSubmitError(error instanceof Error ? error.message : t("pullRequest.linkError"));
    }
    submittingRef.current = false;
    setPending(false);
    if (linked) onOpenChange(false);
  };

  const validation = !dirty
    ? null
    : reference.trim().length === 0
      ? t("pullRequest.linkEmpty")
      : resolved === null
        ? t("pullRequest.linkInvalid")
        : "error" in resolved
          ? resolved.error === "Paste the full pull request URL; this thread has no repository to resolve the number against."
            ? t("pullRequest.linkNoRepository")
            : resolved.error.startsWith("No project in this environment can read ")
              ? t("pullRequest.linkNoProject", { repository: resolved.error.slice("No project in this environment can read ".length, -1) })
              : resolved.error.startsWith("Paste a full URL; this project's host has no known ") && ownProject.project
                ? t("pullRequest.linkNoHostUrl", { kind: ownProject.project.terminology.singular })
                : resolved.error
          : null;

  return (
    <Dialog open={open} onOpenChange={(next) => (pending ? undefined : onOpenChange(next))}>
      <DialogPopup className="max-w-xl" showCloseButton={!pending}>
        <DialogHeader>
          <DialogTitle>{t("pullRequest.linkTitle")}</DialogTitle>
          <DialogDescription>
            {t("pullRequest.linkDescription")}
          </DialogDescription>
        </DialogHeader>
        <DialogPanel>
          <label htmlFor={inputId} className="sr-only">
            {t("pullRequest.linkPlaceholder")}
          </label>
          <Input
            id={inputId}
            autoFocus
            placeholder={t("pullRequest.linkPlaceholder")}
            value={reference}
            readOnly={pending}
            onChange={(event) => {
              setDirty(true);
              setReference(event.target.value);
            }}
            onKeyDown={(event) => {
              if (event.key !== "Enter" || event.repeat || isImeComposingEvent(event)) {
                return;
              }
              event.preventDefault();
              void submit();
            }}
          />
          {resolved !== null && "link" in resolved ? (
            <p className="truncate text-muted-foreground text-xs tabular-nums">
              {resolved.link.host}/{resolved.link.repository} #{resolved.link.number}
            </p>
          ) : null}
          {(validation ?? submitError) ? (
            <p role="alert" className="text-xs text-[var(--signal-danger-text)]">{validation ?? submitError}</p>
          ) : null}
        </DialogPanel>
        <DialogFooter>
          <Button type="button" variant="outline" size="sm" onClick={() => onOpenChange(false)} disabled={pending}>
            {t("settings.archived.cancel")}
          </Button>
          <Button
            type="button"
            size="sm"
            onClick={() => void submit()}
            disabled={pending || resolved === null || "error" in resolved}
          >
            {pending ? t("pullRequest.linking") : t("pullRequest.link")}
          </Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}

