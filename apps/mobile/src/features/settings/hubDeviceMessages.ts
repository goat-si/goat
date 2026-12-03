import type { HubDeviceText } from "@goat/client-runtime/state/hub-fleet";
import type { HubLinkText } from "@goat/client-runtime/state/hub-link-traffic";
import type { ChildSetupText } from "@goat/client-runtime/hub-devices";
import { useGT, useFormattingLocale } from "../../i18n/I18nProvider";

export function useHubChildSetupText(): ChildSetupText {
  const gt = useGT();
  return {
    reasons: {
      home_unavailable: gt("the hub's OpenCodex cannot install it"),
      platform_unsupported: gt("platform not supported"),
      goat_runtime_missing: gt(
        "GOAT isn't installed there yet; GOAT installs it first, then retries",
      ),
      npm_missing: gt("npm missing"),
      install_failed: gt("install failed"),
      ocx_unusable: gt("OpenCodex does not run there"),
      runtime_unhealthy: gt("OpenCodex not answering"),
      unreachable: gt("machine unreachable"),
      link_failed: gt("link failed"),
      consent_revoked: gt("turned off because the session that allowed it lost access"),
      setup_step_timeout: gt("A setup step timed out. Retry setup."),
    },
    states: {
      running: gt("Setting up as OpenCodex Child"),
      child: gt("Linked · Codex not verified"),
      degraded: gt("OpenCodex Child degraded"),
      blocked: gt("OpenCodex Child setup blocked"),
    },
    steps: {
      goat_available: gt("Prepare GOAT"),
      opencodex_running: gt("Start OpenCodex"),
      link_established: gt("Link to Home"),
      codex_installed: gt("Install Codex"),
      instance_routed: gt("Route Codex through Home"),
      inference_verified: gt("Verify a request through Home"),
    },
    actions: {
      none: null,
      continue_setup: gt("Continue setup"),
      retry: gt("Continue setup"),
      reconnect_home: gt("Repair link"),
      review_settings: gt("Review this Child's provider settings, then refresh status."),
      update_goat: gt("Update GOAT on Home and this Child, then refresh status."),
    },
    ready: gt("Ready"),
    unavailable: gt("Setup status unavailable. Refresh status."),
    withReason: (state, reason) => gt("{state}: {reason}", { state, reason }),
  };
}

export function useHubNodeClassMessages() {
  const gt = useGT();
  const locale = useFormattingLocale();
  return {
    locale,
    word: (word: string) => {
      switch (word) {
        case "Disposable":
          return gt("Disposable");
        case "Conflict":
          return gt("Conflict");
        case "Still in Pen":
          return gt("Still in Pen");
        case "invited to Pen":
          return gt("invited to Pen");
        case "admitted to Pen":
          return gt("admitted to Pen");
        case "left Pen":
          return gt("left Pen");
        case "in an unknown state":
          return gt("in an unknown state");
        case "waiting to be released":
          return gt("waiting to be released");
        case "removed":
          return gt("removed");
        case "another record has the same SSH host key":
          return gt("another record has the same SSH host key");
        case "another record reaches the same GOAT":
          return gt("another record reaches the same GOAT");
        case "another record names the same GOAT install":
          return gt("another record names the same GOAT install");
        case "another record holds the same link":
          return gt("another record holds the same link");
        case "several records match this device":
          return gt("several records match this device");
        case "the hub reaches it by another route than its Pen alias":
          return gt("the hub reaches it by another route than its Pen alias");
        case "it runs another GOAT than its record names":
          return gt("it runs another GOAT than its record names");
        case "it presented another SSH host key":
          return gt("it presented another SSH host key");
        case "reserved":
          return gt("reserved");
        case "attaching":
          return gt("attaching");
        case "linked":
          return gt("linked");
        case "attached":
          return gt("attached");
        case "failed":
          return gt("failed");
        case "paused":
          return gt("paused");
        case "detaching":
          return gt("detaching");
        case "retired":
          return gt("retired");
        case "returned":
          return gt("returned");
        case "destroyed":
          return gt("destroyed");
        case "kept":
          return gt("kept");
        default:
          return word;
      }
    },
    attached: (person: boolean) =>
      person ? gt("Attached by a person") : gt("Attached by an agent thread"),
    newly: (state: string) => gt("{state} just now", { state }),
    since: (state: string, age: string) => gt("{state} for {age}", { state, age }),
    conflict: (reason: string) => gt("Conflict: {reason}", { reason }),
  };
}

function useHubLinkText(): HubLinkText {
  const gt = useGT();
  const locale = useFormattingLocale();
  return {
    route: (name, via) =>
      via === undefined
        ? gt("route {name}", { name })
        : via === "relay"
          ? gt("via relay {name}", { name })
          : gt("direct {name}", { name }),
    traffic: (path, hour, day) => {
      const kind =
        path === "relay"
          ? gt("relay")
          : path === "direct"
            ? gt("direct")
            : gt("route not confirmed");
      return gt("{kind} {hour} last hour · {day} in 24 h", { kind, hour, day });
    },
    duration: (value, unit) =>
      new Intl.NumberFormat(locale, { style: "unit", unit, unitDisplay: "short" }).format(value),
    measured: (duration) => gt("measured over {duration}", { duration }),
    averaged: (duration) => gt("averaged over {duration} without readings", { duration }),
    uncounted: (count) =>
      gt(
        "↑ is at least: {count, plural, one {# request had no length} other {# requests had no length}}",
        { count },
      ),
    deviceWarning: (threshold) => gt("over {threshold} through the relay in 24 h", { threshold }),
    relayWarning: (sent, threshold) =>
      gt(
        "Children sent {sent} through the Pen relay in 24 h (warning at {threshold}). Nothing is stopped.",
        { sent, threshold },
      ),
    noTraffic: gt("nothing sent in 24 h"),
    httpBodies: gt("HTTP bodies only: link WebSocket traffic not counted"),
    noLinkMeasurement: gt("link traffic not measured"),
    noRouteMeasurement: gt("route not measured"),
    noTransportMeasurement: gt("transport not measured"),
    noTrafficMeasurement: gt("traffic not measured"),
  };
}
export function useHubDeviceText(): HubDeviceText & { link: HubLinkText } {
  const gt = useGT();
  const link = useHubLinkText();
  return {
    link,
    word: (word) => {
      switch (word) {
        case "ok":
          return gt("ok");
        case "degraded":
          return gt("degraded");
        case "broken":
          return gt("broken");
        case "unproven":
          return gt("unproven");
        case "compatible":
          return gt("compatible");
        case "incompatible":
          return gt("incompatible");
        case "connecting":
          return gt("connecting");
        case "connected":
          return gt("connected");
        case "reconnecting":
          return gt("reconnecting");
        case "failed":
          return gt("failed");
        case "idle":
          return gt("idle");
        case "unknown":
          return gt("unknown");
        case "on":
          return gt("on");
        case "off":
          return gt("off");
        case "elevated":
          return gt("elevated");
        case "critical":
          return gt("critical");
        case "not verified":
          return gt("not verified");
        case "not answering":
          return gt("not answering");
        case "update GOAT there":
          return gt("update GOAT there");
        case "no GOAT connection":
          return gt("no GOAT connection");
        case "OpenCodex slow to answer":
          return gt("OpenCodex slow to answer");
        case "OpenCodex not read":
          return gt("OpenCodex not read");

        default:
          return word;
      }
    },
    parity: (status) => gt("Parity {status}", { status }),
    tunnel: (status) => gt("tunnel {status}", { status }),
    version: (version, status) => gt("OpenCodex {version}, {status}", { version, status }),
    fallback: (status) => gt("OpenCodex fallback {status}", { status }),
    pressure: (status) => gt("pressure {status}", { status }),
  };
}
