// What the page metadata of an observation is read from, and whether all of it came back.

/** Preserve observe's empty-cookie fallback while telling metadata consumers when it is incomplete. */
export async function readObservationCookies(
  send: (method: string, params: Record<string, unknown>) => Promise<unknown>,
  urlOrUrls: string | ReadonlyArray<string>,
) {
  const list = typeof urlOrUrls === "string" ? [urlOrUrls] : [...urlOrUrls];
  const deduped = [...new Set(list.filter((u): u is string => typeof u === "string" && u.length > 0))];
  const response = await send("Network.getCookies", { urls: deduped.length > 0 ? deduped : list }).catch(() => null);
  const raw = (response as { cookies?: Array<{ name: string; value: string; httpOnly?: unknown }> } | null)?.cookies;
  return {
    cookies: (raw ?? []).map((cookie) => ({
      name: cookie.name,
      value: cookie.value,
      ...(typeof cookie.httpOnly === "boolean" ? { httpOnly: cookie.httpOnly } : {}),
    })),
    cookiesComplete: Array.isArray(raw) && raw.every((cookie) => typeof cookie?.name === "string" && typeof cookie?.value === "string"),
  };
}

/** The metadata path must not interpret missing snapshot or AX data as an empty page. */
export function hasCompleteMetadataSources(snapshot: unknown, ax: unknown, frames: unknown, metrics: unknown): boolean {
  const page = snapshot as { documents?: Array<{ nodes?: { nodeType?: unknown; nodeName?: unknown; attributes?: unknown; parentIndex?: unknown }; layout?: { nodeIndex?: unknown } }>; strings?: unknown } | null;
  const metricList = (metrics as { metrics?: Array<{ name?: unknown; value?: unknown }> } | null)?.metrics;
  const nodeMetric = Array.isArray(metricList) ? metricList.find((metric) => metric?.name === "Nodes")?.value : undefined;
  const frame = (frames as { frameTree?: { frame?: { id?: unknown } } } | null)?.frameTree?.frame;
  return Array.isArray(page?.strings) && page.strings.every((value) => typeof value === "string") && Array.isArray(page.documents) && page.documents.length > 0 && page.documents.every((doc) => Array.isArray(doc?.nodes?.nodeType) && Array.isArray(doc.nodes.nodeName) && Array.isArray(doc.nodes.attributes) && Array.isArray(doc.nodes.parentIndex) && Array.isArray(doc.layout?.nodeIndex)) && Array.isArray((ax as { nodes?: unknown } | null)?.nodes) && typeof frame?.id === "string" && typeof nodeMetric === "number" && Number.isFinite(nodeMetric);
}
