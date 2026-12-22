import { draggableAtPointScript } from "@goat2/browser-core/shared/dragProbe";
import { SENSITIVE_FIELD_PAGE_SOURCE } from "@goat2/secret-redaction";

export { probeDraggableInIsolatedWorld } from "@goat2/browser-core/shared/dragProbe";

export const DRAGGABLE_AT_POINT_SCRIPT = draggableAtPointScript(SENSITIVE_FIELD_PAGE_SOURCE);
