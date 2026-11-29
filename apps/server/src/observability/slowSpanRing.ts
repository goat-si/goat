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
  const spans: Array<SlowSpan> = [];
  return {
    add: (span: SlowSpan) => {
      for (let i = spans.length - 1; i >= 0; i--) {
        const entry = spans[i];
        if (entry !== undefined && entry.endTime < span.endTime - 60_000) spans.splice(i, 1);
      }
      const index = spans.findIndex((entry) => entry.durationMs < span.durationMs);
      if (index === -1) {
        if (spans.length < 16) spans.push(span);
      } else {
        spans.splice(index, 0, span);
        if (spans.length > 16) spans.pop();
      }
    },
    size: () => spans.length,
    recent: (now: number) =>
      spans.filter((span) => span.endTime >= now - 60_000 && span.endTime <= now),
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
