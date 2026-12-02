// @v1/surfaces/right-panel: lazy subpath for lifted v1 thread right panel, typed against surfaces-right-panel.types.ts.
import type * as Api from "./surfaces-right-panel.types.ts";
import { V1ThreadRightPanel as ThreadRightPanel } from "./rightPanel/V1ThreadRightPanel.tsx";

export const V1ThreadRightPanel: typeof Api.V1ThreadRightPanel = ThreadRightPanel;
