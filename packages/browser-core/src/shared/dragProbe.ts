// HTML5 drag source probe for AutomationDomHelpers.probeDraggableAtPoint, evaluated in an isolated world.

const DRAG_PROBE_WORLD_NAME = "goat2-drag-probe";

/**
 * Runs in an isolated world: the HTML5 drag source under (x, y), walking into open shadow roots and back up
 * through shadow hosts to the nearest draggable="true" element. Its text is blanked when it is or holds a
 * sensitive field, as goatHoldsSensitiveField(el) says; the caller passes the source that declares it (this package
 * does not depend on the redaction rules). Only a boolean and at most 256 characters come back.
 */
export const draggableAtPointScript = (sensitiveFieldSource: string): string => `function(x, y) {${sensitiveFieldSource}
  var el = document.elementFromPoint(x, y);
  for (var depth = 0; el && el.shadowRoot && depth < 32; depth++) {
    var inner = el.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === el) break;
    el = inner;
  }
  var node = el, source = null;
  for (var steps = 0; node && steps < 512; steps++) {
    if (node.nodeType === 1 && String(node.getAttribute("draggable") || "").toLowerCase() === "true") { source = node; break; }
    node = node.nodeType === 11 ? node.host : node.parentNode;
  }
  if (!source) return { draggable: false, text: "" };
  return { draggable: true, text: goatHoldsSensitiveField(source) ? "" : String(source.textContent || "").trim().slice(0, 256) };
}`;

/** Probes the drag source at (x, y) with a draggableAtPointScript; answers "unavailable" when the frame, the world or the script fails. */
export async function probeDraggableInIsolatedWorld(
  send: (method: string, params: Record<string, unknown>) => Promise<unknown>,
  x: number,
  y: number,
  timeoutMs: number,
  script: string,
): Promise<{ readonly draggable: boolean; readonly text: string } | "unavailable"> {
  // An isolated world shares the DOM but none of the page's JavaScript: getters or methods the page
  // redefined on its own prototypes never run here. A page-world evaluate with throwOnSideEffect refuses
  // DOM operations such as elementFromPoint, so the probe could never answer there.
  const tree = (await send("Page.getFrameTree", {})) as { frameTree?: { frame?: { id?: unknown } } } | null;
  const frameId = tree?.frameTree?.frame?.id;
  if (typeof frameId !== "string" || frameId.length === 0) return "unavailable";
  const world = (await send("Page.createIsolatedWorld", { frameId, worldName: DRAG_PROBE_WORLD_NAME })) as {
    executionContextId?: unknown;
  } | null;
  if (typeof world?.executionContextId !== "number") return "unavailable";
  const response = (await send("Runtime.evaluate", {
    contextId: world.executionContextId,
    expression: `(${script})(${Math.round(x)}, ${Math.round(y)})`,
    returnByValue: true,
    awaitPromise: false,
    silent: true,
    timeout: timeoutMs,
  })) as { exceptionDetails?: unknown; result?: { value?: { draggable?: unknown; text?: unknown } } };
  if (response.exceptionDetails) return "unavailable";
  const val = response.result?.value;
  if (!val || typeof val !== "object" || val.draggable !== true) return { draggable: false, text: "" };
  return { draggable: true, text: typeof val.text === "string" ? val.text.slice(0, 256) : "" };
}
