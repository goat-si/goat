import type { OnboardingErrorCode } from "@goat2/client";
import type { SafeGTFn } from "../../i18n/safeGT";

export interface LocalizedOnboardingErrorCopy {
  readonly title: string;
  readonly guidance: string;
}

/** Static-literal GT mapping for all 22 shared onboarding/connection error categories. */
export function localizedOnboardingErrorCopy(
  code: OnboardingErrorCode,
  gt: SafeGTFn,
  options?: { readonly machine?: string },
): LocalizedOnboardingErrorCopy {
  switch (code) {
    case "camera_denied":
      return {
        title: gt("Camera access is turned off"),
        guidance: gt(
          "Allow camera access for GOAT in system settings to scan pairing QR codes, or paste the pairing link instead.",
        ),
      };
    case "disk_full":
      return {
        title: gt("Not enough free storage"),
        guidance: gt(
          "Free up disk space on this device so GOAT can save settings and local state, then try again.",
        ),
      };
    case "port_busy":
      return {
        title: gt("Local GOAT port is already in use"),
        guidance: gt(
          "Another GOAT instance or local service is using the same port. Close the other process or restart GOAT.",
        ),
      };
    case "non_solo_mesh_conflict":
      return {
        title: gt("Machine already belongs to another mesh"),
        guidance: gt(
          "This machine is already part of a different GOAT fleet. Leave the existing mesh in Settings > Machines before joining a new one.",
        ),
      };
    case "wrong_channel_or_version":
      return {
        title: gt("App channel or version mismatch"),
        guidance: gt(
          "Update GOAT on both devices and make sure you are opening links in the same release channel (Dev, Nightly, or Stable).",
        ),
      };
    case "machine_unlisted": {
      const machine = options?.machine ?? gt("Computer");
      return {
        title: gt("Removed from machine"),
        guidance: gt(
          "{machine} no longer lists this phone. Pair it again from Settings › Machines › Devices that can connect › Pair a device on {machine}.",
          { machine },
        ),
      };
    }
    case "stale_or_expired_link":
      return {
        title: gt("Pairing link or code expired"),
        guidance: gt(
          "This invite or pairing code has expired or was already used. Generate a fresh code on your computer and try again.",
        ),
      };
    case "clock_skew":
      return {
        title: gt("Device clock is out of sync"),
        guidance: gt(
          "Enable automatic date and time in system settings so security certificates and pairing tokens validate cleanly.",
        ),
      };
    case "captive_portal":
      return {
        title: gt("Wi-Fi network requires sign-in"),
        guidance: gt(
          "Open a browser to finish signing in to this Wi-Fi captive portal, or switch to another network and retry.",
        ),
      };
    case "tls_proxy":
      return {
        title: gt("Secure connection blocked by proxy or certificate"),
        guidance: gt(
          "A corporate proxy or untrusted certificate interrupted TLS verification. Check your network proxy settings or try another network.",
        ),
      };
    case "offline":
      return {
        title: gt("This device appears to be offline"),
        guidance: gt("Reconnect to Wi-Fi or cellular data, then try again."),
      };
    case "local_network_denied":
      return {
        title: gt("Local Network permission is off"),
        guidance: gt(
          "Allow Local Network access for GOAT in system settings so it can find and pair with nearby computers.",
        ),
      };
    case "firewall_blocked":
      return {
        title: gt("Connection blocked by firewall or Wi-Fi isolation"),
        guidance: gt(
          "Your firewall or router client isolation is blocking direct traffic. Allow GOAT in firewall settings or connect over Tailscale.",
        ),
      };
    case "dns_or_magicdns":
      return {
        title: gt("Could not resolve host address"),
        guidance: gt(
          "Check your DNS connection. If using Tailscale, make sure Tailscale is running and signed in to the same tailnet on both devices.",
        ),
      };
    case "rate_limited":
      return {
        title: gt("Too many attempts right now"),
        guidance: gt("Wait a moment before trying again so the rate limit resets."),
      };
    case "forbidden_or_waitlist":
      return {
        title: gt("Access is restricted for this account"),
        guidance: gt(
          "Redeem an early-access invite code or check your account permissions in Settings > Account.",
        ),
      };
    case "auth_unauthorized":
      return {
        title: gt("Sign-in expired or cancelled"),
        guidance: gt("Start sign-in again to refresh your session and finish connecting."),
      };
    case "host_unreachable_or_asleep":
      return {
        title: gt("Computer is unreachable or asleep"),
        guidance: gt(
          "Wake the host computer, confirm GOAT is running on it, and check that both devices can reach each other.",
        ),
      };
    case "timeout":
      return {
        title: gt("Connection timed out"),
        guidance: gt(
          "The host did not reply in time. Check that both devices are awake and online, then try again.",
        ),
      };
    case "os_permission_denied":
      return {
        title: gt("System permission is required"),
        guidance: gt(
          "Grant the requested OS, Keychain, or Accessibility permission in System Settings, then retry.",
        ),
      };
    case "interrupted_or_missing_cli":
      return {
        title: gt("Setup was interrupted or a required CLI is missing"),
        guidance: gt(
          "Check that the provider CLI is installed and your connection stayed active, then retry.",
        ),
      };
    case "unknown":
      return {
        title: gt("Could not complete this step"),
        guidance: gt("Review the message below or copy redacted diagnostics to troubleshoot."),
      };
  }
}
