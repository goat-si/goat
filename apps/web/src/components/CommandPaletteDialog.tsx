import type { ReactNode } from "react";
import type { SearchOverlayMode } from "./CommandPalette.logic";
import { ProjectFilePicker } from "./files/ProjectFilePicker";
import { ProjectContentSearchDialog } from "./search/ProjectContentSearchDialog";

export function CommandPaletteDialog(props: {
  mode: SearchOverlayMode;
  setOpen: (open: boolean) => void;
  children: ReactNode;
}) {
  if (props.mode === "files") return <ProjectFilePicker setOpen={props.setOpen} />;
  if (props.mode === "content") return <ProjectContentSearchDialog onOpenChange={props.setOpen} />;
  return props.children;
}
