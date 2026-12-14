// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift).
import type { EnvironmentId } from "@goat2/contracts";
import type {
  CommandPaletteOpenIntent,
  CommandPaletteReturnContext,
  CommandPaletteView,
  SearchOverlayMode,
} from "../../components/CommandPalette.logic";

/** GOAT 2 (lane RP): a palette view that only says, in place (role="alert"), why its action cannot run. */
export type NoticePaletteView = CommandPaletteView & { readonly notice?: string };

export type OpenCommandPaletteDialogProps = {
  readonly mode: SearchOverlayMode;
  readonly open: boolean;
  readonly openIntent: CommandPaletteOpenIntent | null;
  readonly setOpen: (open: boolean) => void;
  readonly openChildSearch: (
    mode: "files" | "content",
    context: CommandPaletteReturnContext,
  ) => void;
  readonly initialContext: CommandPaletteReturnContext | undefined;
  readonly clearOpenIntent: () => void;
  readonly openTemplates: (environmentId: EnvironmentId) => void;
};
