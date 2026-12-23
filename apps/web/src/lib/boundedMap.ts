export interface MapBounds<K, V> {
  readonly max: number;
  readonly maxWeight?: number;
  readonly weigh?: (value: V) => number;
  /** An entry something on screen still reads; it is never dropped. */
  readonly inUse?: (key: K, value: V) => boolean;
}

/**
 * Drops the oldest entries (first inserted) until the map is within its bounds. The newest entry always stays. To make it
 * least recently used, delete and set an entry again when it is used.
 */
export function trimOldest<K, V>(map: Map<K, V>, { max, maxWeight = Infinity, weigh, inUse }: MapBounds<K, V>): void {
  let weight = 0;
  if (weigh) for (const value of map.values()) weight += weigh(value);
  let left = map.size;
  for (const [key, value] of [...map]) {
    if (map.size <= max && weight <= maxWeight) return;
    if (--left === 0) return;
    if (inUse?.(key, value)) continue;
    map.delete(key);
    if (weigh) weight -= weigh(value);
  }
}
