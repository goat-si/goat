import { CursorOrigin as pure } from "@goat2/client/forge-definitions";
import { brandForgeValue, type SourceControlDefinition } from "@goat/source-control-core/shared/definition";

export const definition = brandForgeValue<typeof pure.definition & SourceControlDefinition>(pure.definition);
export const { CURSOR_ORIGIN_GIT_HOST, CURSOR_ORIGIN_WEB_BASE_URL, parseChangeRequestUrl } = pure;
