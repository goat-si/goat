// Shared GenUI card types, kept apart so the surface and node view never import each other.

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
}
