// One artifact in the library: a card with the beginning of its text, a line of a list, or a row of the narrow list beside
// an open artifact. Nothing of the artifact runs here: a preview is plain text, or bars drawn from a chart's numbers.
import type { MouseEvent } from "react";
import type { HostClient } from "../../host/client.ts";
import { libraryTime, servesArtifactLibrary, type ArtifactLibrarySort, type ArtifactLibraryView } from "../../host/artifacts.ts";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { confirmDialog } from "../../surfaces.ts";
import { useArtifactsFeed } from "../api.ts";
import { ArtifactKindIcon, ArtifactStarIcon } from "../ArtifactIcons.tsx";
import { ArtifactQuickActions } from "../ArtifactQuickActions.tsx";
import { relativeTime } from "../artifactGroups.ts";
import { useArtifactPreview } from "./artifactPreviews.ts";
import { chartPreviewBars, previewText } from "./cardPreview.ts";
import type { ItemsLayout } from "./itemsGeometry.ts";
import { purposeName } from "./libraryNames.ts";
import type { LibraryRow } from "./libraryModel.ts";

const TEXT_KINDS = new Set(["html", "markdown", "code"]);

function CardPreview({ client, row }: { readonly client: HostClient; readonly row: LibraryRow }) {
  const { artifact, machine } = row;
  const served = servesArtifactLibrary(useArtifactsFeed(client), machine);
  const readable = TEXT_KINDS.has(artifact.kind) || artifact.kind === "chart_json";
  const preview = useArtifactPreview(client, machine, served && readable ? artifact.latestVersionId : null);
  const text = previewText(preview?.text ?? "", artifact.title);
  const bars = artifact.kind === "chart_json" ? chartPreviewBars(preview?.text ?? "") : null;
  if (bars) {
    return (
      <span className="library-preview" data-library-preview="chart" aria-hidden="true">
        <span className="library-preview-bars">{bars.map((height, i) => <i key={i} style={{ height: String(Math.max(4, Math.round(height * 100))) + "%" }} />)}</span>
      </span>
    );
  }
  if (TEXT_KINDS.has(artifact.kind) && text !== "") {
    return <span className="library-preview" data-library-preview={artifact.kind === "code" ? "code" : "text"} aria-hidden="true"><span className="library-preview-text">{text}</span></span>;
  }
  return <span className="library-preview" data-library-preview="kind" aria-hidden="true"><ArtifactKindIcon kind={artifact.kind} size={28} /></span>;
}

interface LibraryItemProps {
  readonly client: HostClient;
  readonly row: LibraryRow;
  readonly layout: ItemsLayout;
  readonly view: ArtifactLibraryView;
  readonly sort: ArtifactLibrarySort;
  readonly projectTitle: string | null;
  /** Minutes since the epoch, for "3 min ago". */
  readonly minute: number;
  /** The keyboard's place in the list. */
  readonly current: boolean;
  /** Open in the page beside this list. */
  readonly open: boolean;
  readonly selecting: boolean;
  readonly selected: boolean;
  readonly onOpen: (row: LibraryRow, newTab: boolean) => void;
  readonly onSelect: (row: LibraryRow, selected: boolean) => void;
}

export function LibraryItem(props: LibraryItemProps) {
  const { client, row, layout } = props;
  const { artifact, machine } = row;
  const t = useWebT();
  const locale = useWebLocale();
  const when = relativeTime(props.sort === "created" ? artifact.createdAtMs : libraryTime(props.view, artifact), props.minute * 60_000, locale);
  const purpose = artifact.purpose === undefined ? null : purposeName(artifact.purpose, t);
  const version = artifact.latestVersion > 1 ? t("artifacts.viewer.version", { version: artifact.latestVersion }) : null;
  const place = machine === null ? null : machine.name || machine.nodeId;
  const meta = layout === "side" ? [when, version] : [purpose, props.projectTitle, when, version, place];
  const click = (event: MouseEvent) => {
    if (props.selecting) props.onSelect(row, !props.selected);
    else props.onOpen(row, event.metaKey || event.ctrlKey);
  };
  return (
    <div className="library-entry artifact-list-select-row" data-layout={layout} data-selected={props.selected ? "" : undefined}>
      <button type="button" className="library-entry-main" data-artifact-row={artifact.artifactId} tabIndex={props.current ? 0 : -1} aria-current={props.open ? "true" : undefined} aria-pressed={props.selecting ? props.selected : undefined} onClick={click}>
        {layout === "grid" ? <CardPreview client={client} row={row} /> : <span className="library-entry-icon"><ArtifactKindIcon kind={artifact.kind} size={16} /></span>}
        <span className="library-entry-title">
          <span className="library-entry-name">{artifact.title}</span>
          {artifact.starred ? <span className="artifact-star-indicator" data-artifact-star-indicator=""><ArtifactStarIcon filled size={12} /></span> : null}
        </span>
        {layout === "list" ? (
          <>
            <span className="library-entry-meta">{purpose}</span>
            <span className="library-entry-meta">{[props.projectTitle, place].filter(Boolean).join(" · ")}</span>
            <span className="library-entry-meta library-entry-when">{[version, when].filter(Boolean).join(" · ")}</span>
          </>
        ) : <span className="library-entry-meta">{meta.filter(Boolean).join(" · ")}</span>}
      </button>
      {props.selecting
        ? <input type="checkbox" className="library-entry-check" data-artifact-select="" tabIndex={-1} aria-label={artifact.title} checked={props.selected} onChange={(event) => props.onSelect(row, event.target.checked)} />
        : <ArtifactQuickActions client={client} artifact={artifact} machine={machine} confirmDelete={confirmDialog} />}
    </div>
  );
}
