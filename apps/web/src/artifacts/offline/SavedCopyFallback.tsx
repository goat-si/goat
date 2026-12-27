// The saved copy of an artifact in its viewer, where the artifact's machine cannot be reached.
import { Suspense, use, useState, type ReactNode } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import type { ZoomDirection } from "../artifactZoom.ts";
import { savedCopy, type SavedCopy } from "./offlineCopies.ts";
import { OfflineArtifactReader } from "./OfflineArtifactReader.tsx";

export interface SavedCopyFallbackProps {
  readonly machine: MachineRef | null;
  readonly artifactId: string;
  readonly renderMarkdown: (text: string) => ReactNode;
  readonly actions?: ReactNode;
  /** A zoom chord pressed inside an HTML copy. */
  readonly onZoom?: ((direction: ZoomDirection) => void) | undefined;
  /** Shown while the copy is looked up, and when there is none. */
  readonly children: ReactNode;
}

/** Looks one artifact up once: its place gives it a key per artifact. */
export function SavedCopyFallback(props: SavedCopyFallbackProps) {
  const [found] = useState(() => savedCopy(props.machine, props.artifactId));
  return <Suspense fallback={props.children}><Found {...props} found={found} /></Suspense>;
}

function Found(props: SavedCopyFallbackProps & { readonly found: Promise<SavedCopy | null> }) {
  const copy = use(props.found);
  return copy ? <OfflineArtifactReader copy={copy} renderMarkdown={props.renderMarkdown} actions={props.actions} onZoom={props.onZoom} /> : props.children;
}
