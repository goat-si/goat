import type {
  Observation,
  ObservedElement,
  ScreenTabCondition,
  ScreenTabTarget,
  TabNavPhase,
} from "./observation.ts";

/** Linear-time wildcard matcher (`*` and `?`) with zero regex backtracking. */
export function globMatches(pattern: string, value: string): boolean {
  let p = 0;
  let v = 0;
  let star = -1;
  let match = 0;
  while (v < value.length) {
    if (p < pattern.length && (pattern[p] === "?" || pattern[p] === value[v])) {
      p += 1;
      v += 1;
    } else if (p < pattern.length && pattern[p] === "*") {
      star = p;
      match = v;
      p += 1;
    } else if (star !== -1) {
      p = star + 1;
      match += 1;
      v = match;
    } else {
      return false;
    }
  }
  while (p < pattern.length && pattern[p] === "*") p += 1;
  return p === pattern.length;
}

export function parseTarget(raw: unknown): ScreenTabTarget | null {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  if (obj["kind"] === "ref") {
    const el = obj["elementRef"];
    if (el === null || typeof el !== "object" || Array.isArray(el)) return null;
    const node = el as Record<string, unknown>;
    const backendNodeId = node["backendNodeId"];
    if (typeof backendNodeId !== "number" || !Number.isSafeInteger(backendNodeId) || backendNodeId <= 0) return null;
    const frameId = node["frameId"];
    if (frameId !== undefined && typeof frameId !== "string") return null;
    return {
      kind: "ref",
      elementRef: {
        backendNodeId,
        ...(frameId !== undefined ? { frameId } : {}),
      },
    };
  }
  if (obj["kind"] === "selector") {
    const selector = obj["selector"];
    if (typeof selector !== "string" || selector.length === 0 || selector.length > 2048) return null;
    return { kind: "selector", selector };
  }
  if (obj["kind"] === "point") {
    const pt = obj["point"];
    if (pt === null || typeof pt !== "object" || Array.isArray(pt)) return null;
    const coords = pt as Record<string, unknown>;
    if (
      typeof coords["x"] !== "number" ||
      !Number.isFinite(coords["x"]) ||
      typeof coords["y"] !== "number" ||
      !Number.isFinite(coords["y"])
    ) {
      return null;
    }
    return { kind: "point", point: { x: coords["x"], y: coords["y"] } };
  }
  return null;
}

// Page load states the Desktop browser takes too: load, domContentLoaded and networkIdle all mean the nav phase "loaded".
const LOAD_STATES: ReadonlySet<string> = new Set(["idle", "loading", "loaded", "failed", "load", "domContentLoaded", "networkIdle"]);

export function loadStateMet(navPhase: TabNavPhase, expected: NonNullable<ScreenTabCondition["loadState"]>): boolean {
  return expected === "load" || expected === "domContentLoaded" || expected === "networkIdle" ? navPhase === "loaded" : navPhase === expected;
}

export function parseCondition(raw: unknown): ScreenTabCondition | null {
  if (raw === null || typeof raw !== "object" || Array.isArray(raw)) return null;
  const obj = raw as Record<string, unknown>;
  const loadState = obj["loadState"];
  if (loadState !== undefined && !LOAD_STATES.has(loadState as string)) return null;
  let target: ScreenTabTarget | undefined;
  if (obj["target"] !== undefined) {
    const parsed = parseTarget(obj["target"]);
    if (!parsed) return null;
    target = parsed;
  }
  if (obj["text"] !== undefined && typeof obj["text"] !== "string") return null;
  if (obj["urlIncludes"] !== undefined && typeof obj["urlIncludes"] !== "string") return null;
  if (obj["urlGlob"] !== undefined && typeof obj["urlGlob"] !== "string") return null;
  if (obj["enabled"] !== undefined && typeof obj["enabled"] !== "boolean") return null;
  if (obj["checked"] !== undefined && typeof obj["checked"] !== "boolean") return null;
  if (obj["selected"] !== undefined && typeof obj["selected"] !== "boolean") return null;
  if (obj["state"] !== undefined && typeof obj["state"] !== "string") return null;
  return {
    ...(typeof obj["text"] === "string" ? { text: obj["text"] } : {}),
    ...(typeof obj["urlIncludes"] === "string" ? { urlIncludes: obj["urlIncludes"] } : {}),
    ...(typeof obj["urlGlob"] === "string" ? { urlGlob: obj["urlGlob"] } : {}),
    ...(loadState !== undefined ? { loadState: loadState as NonNullable<ScreenTabCondition["loadState"]> } : {}),
    ...(target !== undefined ? { target } : {}),
    ...(typeof obj["enabled"] === "boolean" ? { enabled: obj["enabled"] } : {}),
    ...(typeof obj["checked"] === "boolean" ? { checked: obj["checked"] } : {}),
    ...(typeof obj["selected"] === "boolean" ? { selected: obj["selected"] } : {}),
    ...(typeof obj["state"] === "string" ? { state: obj["state"] } : {}),
  };
}

export function parseRoleSelector(selector: string): { readonly role: string; readonly name?: string } | null {
  const match = /^role=([a-zA-Z0-9_-]+)(?:\[name=("(?:[^"\\]|\\.)*")(?:\s+s)?\])?$/.exec(selector.trim());
  if (!match) return null;
  const role = match[1]?.toLowerCase();
  if (!role) return null;
  if (match[2] === undefined) return { role };
  try {
    const name = JSON.parse(match[2]) as unknown;
    return typeof name === "string" ? { role, name } : null;
  } catch {
    return null;
  }
}

export function findByRoleSelector(
  obs: Observation,
  parsed: { readonly role: string; readonly name?: string },
): ObservedElement | null {
  return (
    obs.elements.find(
      (el) =>
        el.role.toLowerCase() === parsed.role &&
        (parsed.name === undefined || el.name === parsed.name || el.text === parsed.name),
    ) ?? null
  );
}

/** Evaluates a verify_state / wait_for condition against current tab status and observation. */
export function evaluateCondition(input: {
  readonly status: { readonly url: string; readonly title: string; readonly navPhase: TabNavPhase };
  readonly condition: ScreenTabCondition;
  readonly observation?: Observation;
  readonly resolvedSelectorNodeId?: number | null;
}): { readonly met: boolean; readonly url: string; readonly title: string; readonly navPhase: TabNavPhase } {
  const { status, condition, observation, resolvedSelectorNodeId } = input;
  let met = true;
  if (condition.loadState !== undefined && !loadStateMet(status.navPhase, condition.loadState)) met = false;
  if (met && condition.urlIncludes !== undefined && !status.url.includes(condition.urlIncludes)) met = false;
  if (met && condition.urlGlob !== undefined && !globMatches(condition.urlGlob, status.url)) met = false;

  if (met && condition.text !== undefined && observation) {
    const needle = condition.text;
    const hasText =
      observation.title.includes(needle) ||
      observation.elements.some(
        (el) => (el.text?.includes(needle) ?? false) || (el.name?.includes(needle) ?? false),
      );
    if (!hasText) met = false;
  }

  if (met && condition.target !== undefined && observation) {
    let element: ObservedElement | null = null;
    if (condition.target.kind === "ref") {
      const targetId = condition.target.elementRef.backendNodeId;
      element = observation.elements.find((el) => el.backendNodeId === targetId) ?? null;
    } else if (condition.target.kind === "selector") {
      const roleQuery = parseRoleSelector(condition.target.selector);
      if (roleQuery) {
        element = findByRoleSelector(observation, roleQuery);
      } else if (typeof resolvedSelectorNodeId === "number") {
        element = observation.elements.find((el) => el.backendNodeId === resolvedSelectorNodeId) ?? null;
      }
    } else {
      const { x, y } = condition.target.point;
      element =
        observation.elements.find(
          (el) =>
            el.bounds !== undefined &&
            x >= el.bounds.x &&
            x <= el.bounds.x + el.bounds.width &&
            y >= el.bounds.y &&
            y <= el.bounds.y + el.bounds.height,
        ) ?? null;
    }

    if (!element) {
      met = condition.state === "hidden" || condition.state === "detached";
    } else {
      const states: ReadonlyArray<string> = element.states ?? [];
      if (condition.enabled !== undefined) {
        const isEnabled = !states.includes("disabled");
        if (isEnabled !== condition.enabled) met = false;
      }
      if (met && condition.checked !== undefined) {
        const isChecked = element.field?.checked ?? states.includes("checked");
        if (isChecked !== condition.checked) met = false;
      }
      if (met && condition.selected !== undefined) {
        const isSelected = states.includes("selected");
        if (isSelected !== condition.selected) met = false;
      }
      if (met && condition.state !== undefined) {
        if (condition.state === "visible") {
          if (states.includes("offscreen") || states.includes("occluded")) met = false;
        } else if (condition.state === "hidden") {
          if (!states.includes("offscreen") && !states.includes("occluded")) met = false;
        } else if (condition.state === "detached") {
          met = false;
        } else if (condition.state !== "attached") {
          if (!states.includes(condition.state)) met = false;
        }
      }
    }
  }

  return { met, url: status.url, title: status.title, navPhase: status.navPhase };
}
