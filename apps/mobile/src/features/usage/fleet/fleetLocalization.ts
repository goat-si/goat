import type { FleetCloudRun } from "@goat2/client-runtime/state/fleet-cloud-agents";
import type { FleetThread } from "@goat2/client-runtime/state/fleet";
import type { SafeGTFn } from "../../../i18n/safeGT";

export function localizedFleetConnectionLabel(label: string, gt: SafeGTFn): string {
  switch (label) {
    case "Status unknown":
      return gt("Status unknown");
    case "Connected":
      return gt("Connected");
    case "Connecting":
      return gt("Connecting");
    case "Unreachable":
      return gt("Unreachable");
    case "Degraded":
      return gt("Degraded");
    case "Reconnecting":
      return gt("Reconnecting");
    case "Needs attention":
      return gt("Needs attention");
    case "Client not supported":
      return gt("Client not supported");
    case "Offline":
      return gt("Offline");
    case "Not connected":
      return gt("Not connected");
    case "Stopped":
      return gt("Stopped");
    case "Cancelled":
      return gt("Cancelled");
    case "Removed from Boat":
      return gt("Removed from Boat");
    case "Starting":
      return gt("Starting");
    case "Stopping":
      return gt("Stopping");
    case "Deleting":
      return gt("Deleting");
    case "Failed":
      return gt("Failed");
    default:
      return label;
  }
}

export function localizedFleetThreadState(state: FleetThread["state"], gt: SafeGTFn): string {
  switch (state) {
    case "running":
      return gt("Running");
    case "attention":
      return gt("Needs you");
    case "reported":
      return gt("Reported");
  }
}

export function localizedFleetCloudRunState(state: FleetCloudRun["state"], gt: SafeGTFn): string {
  switch (state) {
    case "running":
      return gt("Running");
    case "finished":
      return gt("Finished");
    case "link-only":
      return gt("Link only");
  }
}
