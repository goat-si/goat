import * as Context from "effect/Context";
import * as Tracer from "effect/Tracer";

interface SlowSpan {
  readonly name: string;
  readonly durationMs: number;
  readonly endTime: number;
}

export class SlowSpanRing extends Context.Reference<{
  readonly recent: (now: number) => ReadonlyArray<SlowSpan>;
}>("goat/observability/SlowSpanRing", { defaultValue: () => ({ recent: () => [] }) }) {}

export const make = (tracer: Tracer.Tracer) => {
  const buckets = new Map<number, Map<number, Array<SlowSpan>>>();
  const recent = (now: number) =>
    [...buckets.values()]
      .flatMap((bucket) => [...bucket.values()].flat())
      .filter((span) => span.endTime >= now - 60_000 && span.endTime <= now)
      .toSorted((a, b) => b.durationMs - a.durationMs)
      .slice(0, 16);
  const wrapped = Tracer.make({
    ...(tracer.context === undefined ? {} : { context: tracer.context }),
    span(options) {
      const span = tracer.span(options);
      const end = span.end.bind(span);
      span.end = (endTime, exit) => {
        const durationMs = Number(endTime - options.startTime) / 1_000_000;
        if (durationMs >= 200) {
          const ended = Number(endTime / 1_000_000n);
          const second = Math.floor(ended / 1000);
          for (const key of buckets.keys()) if (key < second - 60) buckets.delete(key);
          const bucket = buckets.get(second) ?? new Map<number, Array<SlowSpan>>();
          const entries = bucket.get(ended) ?? [];
          entries.push({ name: options.name, durationMs, endTime: ended });
          entries.sort((a, b) => b.durationMs - a.durationMs);
          if (entries.length > 16) entries.pop();
          bucket.set(ended, entries);
          buckets.set(second, bucket);
        }
        end(endTime, exit);
      };
      return span;
    },
  });
  return { tracer: wrapped, recent };
};
