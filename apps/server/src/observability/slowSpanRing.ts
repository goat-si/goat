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

export const makeBuffer = () => {
  const buckets = new Map<number, Array<SlowSpan>>();
  let latestBucket = Number.NEGATIVE_INFINITY;
  return {
    add: (span: SlowSpan) => {
      const bucketId = Math.floor(span.endTime / 10_000);
      latestBucket = Math.max(latestBucket, bucketId);
      if (bucketId < latestBucket - 6) return;
      for (const id of buckets.keys()) if (id < latestBucket - 6) buckets.delete(id);
      const spans = buckets.get(bucketId) ?? [];
      const index = spans.findIndex((entry) => entry.durationMs < span.durationMs);
      if (index === -1) {
        if (spans.length < 16) spans.push(span);
      } else {
        spans.splice(index, 0, span);
        if (spans.length > 16) spans.pop();
      }
      buckets.set(bucketId, spans);
    },
    size: () => [...buckets.values()].reduce((total, spans) => total + spans.length, 0),
    recent: (now: number) =>
      [...buckets.values()]
        .flat()
        .filter((span) => span.endTime >= now - 60_000 && span.endTime <= now)
        .toSorted((a, b) => b.durationMs - a.durationMs)
        .slice(0, 16),
  };
};

export const make = (tracer: Tracer.Tracer) => {
  const buffer = makeBuffer();
  const recent = buffer.recent;
  const wrapped = Tracer.make({
    ...(tracer.context === undefined ? {} : { context: tracer.context }),
    span(options) {
      const span = tracer.span(options);
      const end = span.end.bind(span);
      span.end = (endTime, exit) => {
        const durationMs = Number(endTime - options.startTime) / 1_000_000;
        if (durationMs >= 200) {
          const ended = Number(endTime / 1_000_000n);
          buffer.add({ name: options.name, durationMs, endTime: ended });
        }
        end(endTime, exit);
      };
      return span;
    },
  });
  return { tracer: wrapped, recent };
};
