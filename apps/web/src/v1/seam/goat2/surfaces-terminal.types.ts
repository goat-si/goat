// @v1/surfaces/terminal type declarations: lazy subpath for lifted v1 thread terminal drawer and project scripts.
import type { ComponentType } from "react";

export declare const V1ThreadTerminal: ComponentType<{
  threadId: string | null;
  cwd: string | null;
  composerArea?: HTMLElement | null;
  skipController?: boolean;
}>;

export declare const V1ThreadProjectScripts: ComponentType<{
  threadId: string | null;
  cwd: string | null;
  displayMode?: "toolbar" | "panel";
}>;
