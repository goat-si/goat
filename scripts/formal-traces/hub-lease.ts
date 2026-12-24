import { bool, num, str, type Expected, type Fields, type KernelRules } from "./types.ts";

const MAX_TTL_MS = 600_000;
const MAX_SKEW_MS = 2_000;

function acquire(prev: Fields, args: Fields): Expected {
  const machine = str(args, "machine");
  const ttl = num(args, "ttl");
  const wall = num(args, "wall");
  const clock = Math.max(num(prev, "clock"), num(args, "now"));
  const same = { ...prev, clock };
  const answer = (out: string, changes: Fields = {}): Expected => ({ out, post: { ...same, ...changes } });

  if (!bool(args, "eligible")) return answer("ineligible");
  if (ttl < 1 || ttl > MAX_TTL_MS) return answer("bad_ttl");
  if (Math.abs(wall - clock) > MAX_SKEW_MS) return answer("clock_skew");

  const held = bool(prev, "held");
  const holder = str(prev, "holder");
  const wait = num(prev, "wait");
  const expires = num(prev, "expires");
  const handBack = str(prev, "handBack");
  const grant = (newWait: number): Expected => {
    const fence = num(args, "fence");
    if (held && fence <= num(prev, "fence")) return answer("stale_fence");
    return answer("granted", {
      held: true,
      holder: machine,
      seq: num(prev, "seq") + 1,
      fence,
      ttl,
      wait: newWait,
      expires: clock + ttl,
      handBack: "",
      pending: "",
      pendingSince: 0,
    });
  };

  if (!held) return grant(ttl);
  if (clock < expires) {
    if (holder !== machine) {
      return answer("held", bool(args, "primary") && handBack === "" ? { handBack: machine } : {});
    }
    if (handBack !== "") return answer("renewed");
    return answer("renewed", { ttl, wait: Math.max(wait, ttl), expires: Math.max(expires, clock + ttl) });
  }
  if (handBack !== "" && handBack !== machine && clock < expires + 2 * wait) return answer("held");
  if (holder === machine) return grant(Math.max(wait, ttl));
  const pending = str(prev, "pending");
  if (pending === machine) {
    const waited = num(args, "waitedFence") === num(prev, "fence") && num(args, "waited") >= wait;
    return waited ? grant(ttl) : answer("held");
  }
  if (pending !== "" && wall < num(prev, "pendingSince") + 2 * wait) return answer("held");
  return answer("held", { pending: machine, pendingSince: wall });
}

/** How long the holder may act, 0 when it may not. */
function timeLeft(prev: Fields, args: Fields, clock: number): number {
  const mine =
    bool(prev, "held") &&
    str(prev, "holder") === str(args, "machine") &&
    num(prev, "fence") === num(args, "fence") &&
    Math.abs(num(args, "wall") - clock) <= MAX_SKEW_MS;
  return mine ? Math.max(0, num(prev, "expires") - clock - num(args, "margin")) : 0;
}

export const hubLease: KernelRules = {
  model: "HubLease",
  initial: () => ({
    clock: 0,
    held: false,
    holder: "",
    seq: 0,
    fence: 0,
    ttl: 0,
    wait: 0,
    expires: 0,
    handBack: "",
    pending: "",
    pendingSince: 0,
  }),
  step({ prev, event: { action, args } }) {
    switch (action) {
      case "acquire":
        return acquire(prev, args);
      case "check": {
        const clock = Math.max(num(prev, "clock"), num(args, "now"));
        return { out: timeLeft(prev, args, clock) > 0 ? "live" : "not_live", post: { ...prev, clock } };
      }
      case "term_grace": {
        const clock = Math.max(num(prev, "clock"), num(args, "now"));
        const live = bool(prev, "held") && num(prev, "clock") < num(prev, "expires");
        const expires = live ? Math.max(num(prev, "expires"), clock + num(prev, "ttl")) : num(prev, "expires");
        return { out: "ok", post: { ...prev, clock, expires } };
      }
      case "set_primary":
        return {
          out: "ok",
          post: { ...prev, handBack: str(prev, "handBack") === str(args, "machine") ? str(prev, "handBack") : "" },
        };
      default:
        return undefined;
    }
  },
  invariants: {
    NoGrantWhileLive: ({ prev, event }) =>
      event.out !== "granted" || !bool(prev, "held") || num(prev, "expires") <= num(event.post, "clock"),
    TakeoverWaits: ({ prev, event }) =>
      event.out !== "granted" ||
      !bool(prev, "held") ||
      str(prev, "holder") === str(event.args, "machine") ||
      (str(prev, "pending") === str(event.args, "machine") &&
        num(event.args, "waitedFence") === num(prev, "fence") &&
        num(event.args, "waited") >= num(prev, "wait")),
    FenceGrows: ({ prev, event }) =>
      event.out === "granted"
        ? num(event.post, "fence") > num(prev, "fence")
        : num(event.post, "fence") === num(prev, "fence"),
    RenewalKeepsLease: ({ prev, event }) =>
      event.out !== "renewed" ||
      (str(prev, "holder") === str(event.args, "machine") && num(event.post, "expires") >= num(prev, "expires")),
    CheckNeedsLiveLease: ({ prev, event }) =>
      event.action !== "check" ||
      num(event.args, "left") === (event.out === "live" ? timeLeft(prev, event.args, num(event.post, "clock")) : 0),
    TimeLeftWithinWait: ({ event }) =>
      num(event.post, "expires") - num(event.post, "clock") <= num(event.post, "wait"),
  },
};
