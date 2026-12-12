import * as Equal from "effect/Equal";

/**
 * Fast structural equality for decoded wire data: plain objects and arrays compare by content,
 * values like `DateTime` use Effect `Equal`, and a missing property equals an `undefined` one.
 *
 * Replaces `Schema.toEquivalence(...)` on hot streaming paths, which re-validates union members
 * against both sides on every tick.
 */
export function sameData(left: unknown, right: unknown): boolean {
  if (Object.is(left, right)) return true;
  if (typeof left !== "object" || typeof right !== "object" || left === null || right === null) {
    return false;
  }
  if (Array.isArray(left)) {
    if (!Array.isArray(right) || left.length !== right.length) return false;
    for (let index = 0; index < left.length; index += 1) {
      if (!sameData(left[index], right[index])) return false;
    }
    return true;
  }
  if (Array.isArray(right)) return false;
  const prototype = Object.getPrototypeOf(left);
  if (prototype !== Object.prototype && prototype !== null) {
    return Equal.isEqual(left) && Equal.equals(left, right);
  }
  if (Object.getPrototypeOf(right) !== prototype) return false;
  const leftRecord = left as Record<string, unknown>;
  const rightRecord = right as Record<string, unknown>;
  for (const key in leftRecord) {
    if (!Object.prototype.hasOwnProperty.call(leftRecord, key)) continue;
    if (!sameData(leftRecord[key], rightRecord[key])) return false;
  }
  for (const key in rightRecord) {
    if (!Object.prototype.hasOwnProperty.call(rightRecord, key)) continue;
    if (!Object.prototype.hasOwnProperty.call(leftRecord, key) && rightRecord[key] !== undefined) {
      return false;
    }
  }
  return true;
}

/**
 * Zero-allocation structural comparison of two plain objects while ignoring a small set of
 * volatile keys (e.g. `text`, `updatedAt`, `lastVisitedAt`) during streaming.
 */
export function sameObjectIgnoringKeys<T extends object>(
  left: T,
  right: T,
  ignoredKeys: ReadonlySet<string>,
): boolean {
  if (left === right) return true;
  const leftRecord = left as Record<string, unknown>;
  const rightRecord = right as Record<string, unknown>;
  for (const key in leftRecord) {
    if (ignoredKeys.has(key) || !Object.prototype.hasOwnProperty.call(leftRecord, key)) continue;
    if (!sameData(leftRecord[key], rightRecord[key])) return false;
  }
  for (const key in rightRecord) {
    if (ignoredKeys.has(key) || !Object.prototype.hasOwnProperty.call(rightRecord, key)) continue;
    if (!Object.prototype.hasOwnProperty.call(leftRecord, key) && rightRecord[key] !== undefined) {
      return false;
    }
  }
  return true;
}
