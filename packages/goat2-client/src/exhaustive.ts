// Exhaustive switches over closed unions. A switch marked `// parity:exhaustive <Union>` ends in a `default:` that calls
// one of these helpers (scripts/check-surface-parity.ts checks the marker), so a new variant fails typecheck on every
// surface that shares the switch instead of falling silently into the default branch.

/** Names an unexpected value without echoing its payload: a primitive as itself, an object by its discriminant. */
function describeUnexpected(value: unknown): string {
  if (value === null || typeof value !== "object") {
    const text = String(value);
    return text.length > 64 ? `${text.slice(0, 64)}…` : text;
  }
  const record = value as { readonly type?: unknown; readonly kind?: unknown };
  const tag = typeof record.type === "string" ? record.type : typeof record.kind === "string" ? record.kind : undefined;
  return tag === undefined ? "an object" : `an object of ${tag.slice(0, 64)}`;
}

/** For unions only this build produces: typecheck fails when a variant is unhandled, and reaching it at run time throws. */
export function assertNever(value: never, context = "value"): never {
  throw new Error(`Unhandled ${context}: ${describeUnexpected(value)}`);
}

/**
 * For closed unions read from another build (a host frame, a stored line): typecheck fails when a known variant is
 * unhandled, while a value a newer build sent takes the fallback at run time instead of throwing.
 */
export function exhaustiveDefault<T>(_value: never, fallback: T): T {
  return fallback;
}
