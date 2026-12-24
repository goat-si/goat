import { canonical, num, nums, type Fields, type KernelRules } from "./types.ts";

const sum = (items: readonly number[]): number => items.reduce((total, item) => total + item, 0);

function push(config: Fields, prev: Fields, args: Fields): { out: string; post: Fields } {
  const [seq, cost, cap] = [num(args, "seq"), num(args, "cost"), num(config, "maxBytes")];
  if (seq !== num(prev, "last") + 1) return { out: "not_consecutive", post: { ...prev, sent: [] } };
  if (cost > cap) return { out: "dropped", post: { ...prev, last: seq, bytes: 0, costs: [], sent: [] } };
  const costs = [...nums(prev, "costs"), cost];
  while (costs.length > num(config, "frames") || sum(costs) > cap) costs.shift();
  return { out: "kept", post: { ...prev, last: seq, bytes: sum(costs), costs, sent: [] } };
}

/** The sequence numbers after `after` up to `last`. */
const later = (after: number, last: number): readonly number[] =>
  Array.from({ length: Math.max(0, last - after) }, (_, i) => after + 1 + i);

export const replayRing: KernelRules = {
  model: "ReplayRing",
  initial: (config) => ({ epoch: num(config, "epoch"), last: num(config, "last"), bytes: 0, costs: [], sent: [] }),
  step({ config, prev, event: { action, args } }) {
    const last = num(prev, "last");
    switch (action) {
      case "push":
        return push(config, prev, args);
      case "resume": {
        const after = num(args, "after");
        const reset = (out: string) => ({ out, post: { ...prev, sent: [] } });
        if (num(args, "epoch") !== num(prev, "epoch")) return reset("epoch_changed");
        if (after > last) return reset("invalid_cursor");
        if (last - after > nums(prev, "costs").length) return reset("too_far_behind");
        return { out: "resumed", post: { ...prev, sent: later(after, last) } };
      }
      case "begin_epoch":
        if (num(args, "epoch") <= num(prev, "epoch")) return { out: "epoch_reused", post: { ...prev, sent: [] } };
        return {
          out: "ok",
          post: { epoch: num(args, "epoch"), last: num(args, "last"), bytes: 0, costs: [], sent: [] },
        };
      default:
        return undefined;
    }
  },
  invariants: {
    WithinBounds: ({ config, event }) => {
      const costs = nums(event.post, "costs");
      const bytes = num(event.post, "bytes");
      return costs.length <= num(config, "frames") && bytes === sum(costs) && bytes <= num(config, "maxBytes");
    },
    NoSilentGap: ({ prev, event }) =>
      event.out !== "resumed" ||
      (num(event.args, "epoch") === num(prev, "epoch") &&
        num(prev, "last") - num(event.args, "after") <= nums(prev, "costs").length &&
        canonical(nums(event.post, "sent")) === canonical(later(num(event.args, "after"), num(prev, "last")))),
    SequenceIsConsecutive: ({ prev, event }) => {
      if (event.action === "begin_epoch" && event.out === "ok") return true;
      const added = event.action === "push" && (event.out === "kept" || event.out === "dropped") ? 1 : 0;
      return num(event.post, "last") === num(prev, "last") + added;
    },
  },
};
