import { bool, canonical, num, str, type KernelRules, type Transition } from "./types.ts";

function paused({ config, prev, event }: Transition): boolean {
  const stall = num(config, "stall");
  return (
    num(event.args, "mono") - num(prev, "mono") >= stall || num(event.args, "wall") - num(prev, "wall") >= stall
  );
}

export const penLivenessPreimage: KernelRules = {
  model: "PenLivenessPreimage",
  initial: () => ({ anchored: false, unanswered: 0, mono: 0, wall: 0, live: false, bound: "" }),
  step(t) {
    const { config, prev, event } = t;
    const { action, args } = event;
    if (action === "release") return { out: "ok", post: { ...prev, live: false, bound: "" } };
    if (action === "authenticate") {
      const presented = str(args, "presented");
      const bound = str(prev, "bound");
      if (bound !== "" && bound !== presented) return { out: "refused", post: prev };
      return { out: bool(prev, "live") ? "replaced" : "first", post: { ...prev, live: true, bound: presented } };
    }
    const seen = { ...prev, mono: num(args, "mono"), wall: num(args, "wall") };
    const anchored = bool(prev, "anchored");
    switch (action) {
      case "probe":
        return { out: "ok", post: anchored ? prev : { ...seen, anchored: true, unanswered: 0 } };
      case "pong":
        return { out: "ok", post: { ...seen, anchored: false, unanswered: 0 } };
      case "tick": {
        if (!anchored) return { out: "alive", post: seen };
        if (paused(t)) return { out: "stalled", post: seen };
        const unanswered = num(prev, "unanswered") + Math.max(0, seen.mono - num(prev, "mono"));
        return { out: unanswered >= num(config, "timeout") ? "dead" : "alive", post: { ...seen, unanswered } };
      }
      default:
        return undefined;
    }
  },
  invariants: {
    StallIsNotDeath: (t) =>
      t.event.action !== "tick" ||
      !bool(t.prev, "anchored") ||
      !paused(t) ||
      (t.event.out !== "dead" && num(t.event.post, "unanswered") === num(t.prev, "unanswered")),
    DeadNeedsFullTimeout: ({ config, prev, event }) =>
      event.out !== "dead" || (bool(prev, "anchored") && num(event.post, "unanswered") >= num(config, "timeout")),
    AnchorIsKept: ({ prev, event }) =>
      event.action !== "probe" || !bool(prev, "anchored") || canonical(event.post) === canonical(prev),
    NoEvictionWithoutPreimage: ({ prev, event }) =>
      event.action !== "authenticate" ||
      event.out === "refused" ||
      str(prev, "bound") === "" ||
      str(prev, "bound") === str(event.args, "presented"),
  },
};
