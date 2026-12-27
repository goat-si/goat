// An artifact named in a message (`[title](goat-artifact://v1/<id>)`, @goat2/client/runtime/shared/artifactLinks): a chip with the
// artifact's own title and kind once this app knows them, the link's words until then. A click opens it in the right
// panel around the message, or where this window has none in that thread elsewhere (rightPanel/openPanelTab.ts). The link only names the artifact: what it shows
// comes from the host's artifact reads, so an id that is gone stays a plain chip whose viewer says so.
import { use } from "react";
import type { ArtifactRecord, MachineRef } from "@goat2/contracts-rs";
import type { ScopedThreadRef } from "@goat2/contracts";
import { formatArtifactLink, type ArtifactLink } from "@goat2/client/runtime/shared/artifactLinks";
import { ArtifactKindIcon } from "./ArtifactIcons.tsx";
import { useArtifactsFeed } from "./api.ts";
import { findArtifact } from "./artifactGroups.ts";
import { internMachine } from "./artifactMachines.ts";
import { useArtifactRecord } from "./useArtifacts.ts";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import type { HostClient } from "../host/client.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { PanelThreadContext } from "../rightPanel/panelThreadContext.ts";
import { ContextChip, ContextChipLabel } from "../components/ContextChip.tsx";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../components/ui/tooltip.tsx";
import { openArtifactWhereThePersonIs, useThreadMachine } from "../components/chat/TurnArtifactCards.tsx";

const KINDS = new Set(["html", "markdown", "svg", "mermaid", "chart_json", "code"]);

interface MarkdownArtifactLinkProps {
  readonly link: ArtifactLink;
  readonly label: string;
  readonly threadRef?: ScopedThreadRef | undefined;
}

export function MarkdownArtifactLink(props: MarkdownArtifactLinkProps) {
  const client = useOptionalHostClient();
  if (client === null) return <span>{props.label}</span>;
  return props.link.host === null ? <UnscopedArtifactLink {...props} client={client} /> : <MachineArtifactLink {...props} client={client} host={props.link.host} />;
}

/** A link that names its machine opens there and nowhere else. Anyone can write one into a message, so drawing it asks
 *  that machine nothing: it shows what this app already holds, and only a click reads from the machine. */
function MachineArtifactLink(props: MarkdownArtifactLinkProps & { readonly client: HostClient; readonly host: string }) {
  const { snapshot } = useFleetFeed();
  const local = findLocalFleetMachine(snapshot)?.status.machine.nodeId ?? null;
  const listed = snapshot?.machines.find((m) => m.status.machine.nodeId === props.host)?.status.machine;
  const machine = props.host === local ? null : internMachine({ nodeId: props.host, name: listed?.name ?? props.host });
  const feed = useArtifactsFeed(props.client);
  return machine === null ? <ReadArtifactLinkChip {...props} first={null} /> : <ArtifactLinkChip {...props} machine={machine} record={findArtifact(feed, machine, props.link.artifactId)} />;
}

/** A link without a machine: the one the message's thread runs on, then this one. */
function UnscopedArtifactLink(props: MarkdownArtifactLinkProps & { readonly client: HostClient }) {
  const machine = useThreadMachine(props.client, props.threadRef ? String(props.threadRef.threadId) : null);
  return <ReadArtifactLinkChip {...props} first={machine} />;
}

/** Reads the artifact by itself on the first machine and on this one, and shows the first machine's where both have it. */
function ReadArtifactLinkChip(props: MarkdownArtifactLinkProps & { readonly client: HostClient; readonly first: MachineRef | null }) {
  const { client, first, link } = props;
  const there = useArtifactRecord(client, first, link.artifactId).record;
  const here = useArtifactRecord(client, null, first === null ? null : link.artifactId).record;
  return there === null && here !== null ? <ArtifactLinkChip {...props} machine={null} record={here} /> : <ArtifactLinkChip {...props} machine={first} record={there} />;
}

function ArtifactLinkChip(props: MarkdownArtifactLinkProps & { readonly machine: MachineRef | null; readonly record: ArtifactRecord | null }) {
  const { link, machine, record } = props;
  const t = useWebT();
  const panel = use(PanelThreadContext) ?? (props.threadRef ? String(props.threadRef.threadId) : null);
  const title = record?.title.trim() || props.label.trim() || t("artifacts.chip.untitled");
  const kind = record?.kind ?? null;
  const kindLabel = kind === null ? null : t(("artifacts.kind." + (KINDS.has(kind) ? kind : "code")) as "artifacts.kind.html");
  const version = link.version === null ? null : t("artifacts.viewer.version", { version: link.version });
  const badge = [kindLabel, version].filter((part) => part !== null).join(" · ");
  const detail = [
    kindLabel ?? t("artifacts.chip.untitled"),
    version,
    machine === null ? null : machine.name || machine.nodeId,
  ].filter((part) => part !== null).join(" · ");
  const tooltip = t("artifacts.chip.open", { title, status: detail });
  return (
    <Tooltip>
      <TooltipTrigger
        data-slot="context-chip"
        render={
          <ContextChip
            kind="thread"
            render={
              <button
                type="button"
                data-markdown-artifact-link={link.artifactId}
                data-markdown-artifact-host={machine?.nodeId}
                data-markdown-copy={formatArtifactLink(link, title)}
                aria-label={tooltip}
                onClick={() => openArtifactWhereThePersonIs({ artifactId: link.artifactId, machine, title, version: link.version }, panel)}
              />
            }
          />
        }
      >
        <ArtifactKindIcon kind={kind ?? "markdown"} />
        <ContextChipLabel>{title}</ContextChipLabel>
        {badge === "" ? null : <span data-markdown-artifact-kind={kind ?? undefined} className="shrink-0 text-muted-foreground">{badge}</span>}
      </TooltipTrigger>
      <TooltipPopup side="top">{tooltip}</TooltipPopup>
    </Tooltip>
  );
}
