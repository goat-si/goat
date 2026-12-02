// @v1/surfaces/terminal: lazy subpath for lifted v1 thread terminal drawer and project scripts, typed against surfaces-terminal.types.ts.
import type * as Api from "./surfaces-terminal.types.ts";
import {
  V1ThreadProjectScripts as ThreadProjectScripts,
  V1ThreadTerminal as ThreadTerminal,
} from "./V1ThreadTerminal.tsx";

export const V1ThreadTerminal: typeof Api.V1ThreadTerminal = ThreadTerminal;
export const V1ThreadProjectScripts: typeof Api.V1ThreadProjectScripts = ThreadProjectScripts;
