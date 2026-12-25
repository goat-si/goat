export type ConfirmDialogVariant = "default" | "destructive";

export interface ConfirmDialogOptions {
  readonly variant?: ConfirmDialogVariant;
  /** Which button takes focus on open. Defaults to Cancel; destructive confirms always keep Cancel. */
  readonly initialFocus?: "confirm" | "cancel";
  /** What the buttons say, in the interface language ("Delete"). Default to "Confirm" and "Cancel". */
  readonly labels?: { readonly confirm: string; readonly cancel?: string };
}
