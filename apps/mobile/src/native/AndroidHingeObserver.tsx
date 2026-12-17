import type { VerticalHinge } from "../lib/layout";

/** Hinge callback: legacy vertical hinge (view, window coordinates) and the raw display feature, if any. */
export type AndroidHingeChange = (
  hinge: VerticalHinge | null,
  windowHinge: VerticalHinge | null,
  feature: unknown,
) => void;

export function AndroidHingeObserver(_props: { readonly onChange: AndroidHingeChange }) {
  return null;
}
