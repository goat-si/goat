/** The entry at an index the caller has already bounded; throws instead of returning undefined. */
export function entryAt<T>(values: ReadonlyArray<T>, index: number): T {
  const value = values[index];
  if (value === undefined) throw new RangeError(`No entry at index ${index} of ${values.length}`);
  return value;
}
