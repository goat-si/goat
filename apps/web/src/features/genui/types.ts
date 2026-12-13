// L3 types for the Declarative GenUI Interactive Card renderer (PRD Part 6).
import type { ReactNode } from "react";
import type { GenUiResolvedIntent } from "@goat2/client/genui";

export interface GenUiCardCopy {
  readonly streamingLabel: string;
  readonly dismissedLabel: string;
  readonly restoreLabel: string;
  readonly dismissLabel: string;
  readonly copiedLabel: string;
  readonly copyLabel: string;
  readonly resetLabel: string;
  readonly expandLabel: string;
  readonly collapseLabel: string;
  readonly commandProposalPrefix: string;
  readonly openFileUnavailable: string;
  readonly actionSent: string;
}

export interface GenUiCardProps {
  readonly code: string;
  readonly isFinal: boolean;
  readonly title?: string | undefined;
  readonly canOperateHost?: boolean | undefined;
  readonly copy: GenUiCardCopy;
  readonly onIntent?: ((intent: GenUiResolvedIntent) => boolean | void | Promise<void>) | undefined;
  readonly fallback?: ReactNode;
}
