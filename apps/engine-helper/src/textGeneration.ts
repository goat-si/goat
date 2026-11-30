// Shared helpers for one-shot structured text generation inside apps/engine-helper.
// `extractJsonObject` is ported verbatim from GOAT v1 packages/shared/src/schemaJson.ts:187-233.
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { HelperError } from "./protocol.ts";

export function extractJsonObject(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed.length === 0) {
    return trimmed;
  }

  const start = trimmed.indexOf("{");
  if (start < 0) {
    return trimmed;
  }

  let depth = 0;
  let inString = false;
  let escaping = false;
  for (let index = start; index < trimmed.length; index += 1) {
    const char = trimmed[index];
    if (inString) {
      if (escaping) {
        escaping = false;
      } else if (char === "\\") {
        escaping = true;
      } else if (char === '"') {
        inString = false;
      }
      continue;
    }

    if (char === '"') {
      inString = true;
      continue;
    }

    if (char === "{") {
      depth += 1;
      continue;
    }

    if (char === "}") {
      depth -= 1;
      if (depth === 0) {
        return trimmed.slice(start, index + 1);
      }
    }
  }

  return trimmed.slice(start);
}

/** Parse one JSON object/value from raw model text; never quotes the raw output in errors. */
export function parseJsonReply(raw: string, provider: string): unknown {
  const candidate = extractJsonObject(raw);
  if (!candidate) {
    throw new HelperError("transport", `${provider} returned empty output.`);
  }
  try {
    return JSON.parse(candidate) as unknown;
  } catch {
    throw new HelperError("transport", `${provider} returned invalid structured output.`);
  }
}

export interface DeadlineSignal {
  readonly signal: AbortSignal;
  readonly timedOut: () => boolean;
  readonly dispose: () => void;
}

/** Combines a parent AbortSignal with a hard millisecond deadline. */
export function createDeadlineSignal(timeoutMs: number, parent?: AbortSignal): DeadlineSignal {
  const controller = new AbortController();
  let didTimeout = false;
  const ms = Number.isFinite(timeoutMs) && timeoutMs > 0 ? Math.floor(timeoutMs) : 180_000;
  const onParentAbort = () => controller.abort(parent?.reason ?? new Error("cancelled"));
  if (parent?.aborted) {
    onParentAbort();
  } else {
    parent?.addEventListener("abort", onParentAbort, { once: true });
  }
  const timer = setTimeout(() => {
    didTimeout = true;
    controller.abort(new Error("timed out"));
  }, ms);
  timer.unref();
  return {
    signal: controller.signal,
    timedOut: () => didTimeout,
    dispose: () => {
      clearTimeout(timer);
      parent?.removeEventListener("abort", onParentAbort);
    },
  };
}

/** Run `fn` inside a fresh empty private temp directory, always removing it afterwards. */
export async function withTempDir<T>(prefix: string, fn: (dir: string) => Promise<T>): Promise<T> {
  const dir = await mkdtemp(join(tmpdir(), prefix));
  try {
    return await fn(dir);
  } finally {
    await rm(dir, { recursive: true, force: true }).catch(() => {});
  }
}
