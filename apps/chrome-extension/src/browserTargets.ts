// Single source of truth for 3-target WebExtension manifest generation & contract validation:
// - Chromium MV3 (Chrome 125+, Edge, Brave, Opera, Vivaldi)
// - Firefox 128+ MV3 (browser_specific_settings.gecko + background.scripts + Firefox-safe permissions)
// - Safari Web Extension (Safari 17+ MV3, Safari-safe permissions & background)
//
// Strictly erasable TypeScript so Node 22 build/lint scripts import it directly with zero duplication.

export type BrowserTarget = "chromium" | "firefox" | "safari";

export const BROWSER_TARGETS: readonly BrowserTarget[] = ["chromium", "firefox", "safari"];

export const FIREFOX_GECKO_ID = "browser-bridge@goat.si";
export const FIREFOX_STRICT_MIN_VERSION = "128.0";
export const CHROMIUM_MIN_VERSION = "125";
export const EXPECTED_EXTENSION_CSP = "script-src 'self'; object-src 'self'";
export const REQUIRED_ICON_SIZES: readonly number[] = [16, 32, 48, 128];

export const FORBIDDEN_MANIFEST_KEYS: readonly string[] = [
  "host_permissions",
  "optional_host_permissions",
  "content_scripts",
  "externally_connectable",
  "web_accessible_resources",
];

export const FORBIDDEN_MANIFEST_TOKENS: readonly string[] = [
  "<all_urls>",
  "externally_connectable",
  "content_scripts",
  '"offscreen"',
];

export interface TargetManifestSpec {
  readonly target: BrowserTarget;
  readonly archiveExtension: "zip" | "xpi";
  readonly permissions: readonly string[];
  readonly optionalPermissions: readonly string[];
  readonly backgroundMode: "service_worker" | "scripts";
  readonly incognito: "not_allowed" | null;
  readonly minimumChromeVersion: string | null;
  readonly gecko: { readonly id: string; readonly strictMinVersion: string } | null;
}

export const TARGET_MANIFEST_SPECS: Readonly<Record<BrowserTarget, TargetManifestSpec>> = {
  chromium: {
    target: "chromium",
    archiveExtension: "zip",
    permissions: ["alarms", "debugger", "nativeMessaging", "storage", "tabGroups", "tabs"],
    optionalPermissions: ["downloads", "notifications"],
    backgroundMode: "service_worker",
    incognito: "not_allowed",
    minimumChromeVersion: CHROMIUM_MIN_VERSION,
    gecko: null,
  },
  firefox: {
    target: "firefox",
    archiveExtension: "xpi",
    // Firefox 128+ MV3 omits Chrome-only debugger/tabGroups, downloads (no onDeterminingFilename),
    // and webRequest (inert without host_permissions / <all_urls> which store policy forbids).
    // Navigation & private-IP/DNS-rebinding defense uses webNavigation + tabs.onUpdated + host policy.
    permissions: ["alarms", "nativeMessaging", "storage", "tabs", "webNavigation"],
    optionalPermissions: ["notifications"],
    backgroundMode: "scripts",
    incognito: "not_allowed",
    minimumChromeVersion: null,
    gecko: {
      id: FIREFOX_GECKO_ID,
      strictMinVersion: FIREFOX_STRICT_MIN_VERSION,
    },
  },
  safari: {
    target: "safari",
    archiveExtension: "zip",
    // Safari 17+ Web Extensions omit debugger, tabGroups, downloads, and incognito: "not_allowed"
    // (Private Browsing is OFF by default in Safari Settings and permanently blocked at runtime by UrlGuard).
    permissions: ["alarms", "nativeMessaging", "storage", "tabs", "webNavigation"],
    optionalPermissions: ["notifications"],
    backgroundMode: "service_worker",
    incognito: null,
    minimumChromeVersion: null,
    gecko: null,
  },
};

export function isBrowserTarget(value: string): value is BrowserTarget {
  return value === "chromium" || value === "firefox" || value === "safari";
}

export function buildIconMap(): Record<string, string> {
  return {
    "16": "icons/icon-16.png",
    "32": "icons/icon-32.png",
    "48": "icons/icon-48.png",
    "128": "icons/icon-128.png",
  };
}

export function generateTargetManifest(
  baseManifest: Readonly<Record<string, unknown>>,
  target: BrowserTarget,
  options: { readonly distRelative?: boolean } = {},
): Record<string, unknown> {
  const spec = TARGET_MANIFEST_SPECS[target];
  const distRelative = options.distRelative ?? true;
  const prefix = distRelative ? "" : "dist/";
  const iconMap = buildIconMap();

  const rawAction =
    typeof baseManifest["action"] === "object" && baseManifest["action"] !== null
      ? (baseManifest["action"] as Record<string, unknown>)
      : {};
  const defaultTitle =
    typeof rawAction["default_title"] === "string"
      ? rawAction["default_title"]
      : "GOAT Browser Bridge";

  const background: Record<string, unknown> =
    spec.backgroundMode === "scripts"
      ? { scripts: [`${prefix}background.js`], type: "module" }
      : { service_worker: `${prefix}background.js`, type: "module" };

  const out: Record<string, unknown> = {
    manifest_version: 3,
    name: typeof baseManifest["name"] === "string" ? baseManifest["name"] : "GOAT Browser Bridge",
    version: typeof baseManifest["version"] === "string" ? baseManifest["version"] : "0.1.0",
    description:
      typeof baseManifest["description"] === "string"
        ? baseManifest["description"]
        : "Connects your local GOAT desktop or CLI assistant to selected browser tabs with explicit human control and privacy guards.",
  };

  if (spec.minimumChromeVersion !== null) {
    out["minimum_chrome_version"] = spec.minimumChromeVersion;
  }
  if (spec.gecko !== null) {
    out["browser_specific_settings"] = {
      gecko: {
        id: spec.gecko.id,
        strict_min_version: spec.gecko.strictMinVersion,
      },
    };
  }
  if (spec.incognito !== null) {
    out["incognito"] = spec.incognito;
  }

  out["permissions"] = [...spec.permissions];
  out["optional_permissions"] = [...spec.optionalPermissions];
  out["content_security_policy"] = {
    extension_pages: EXPECTED_EXTENSION_CSP,
  };
  out["background"] = background;
  out["action"] = {
    default_title: defaultTitle,
    default_popup: `${prefix}popup.html`,
    default_icon: iconMap,
  };
  out["options_ui"] = {
    page: `${prefix}options.html`,
    open_in_tab: false,
  };
  out["icons"] = iconMap;

  return out;
}

function validateIconMap(iconObj: unknown, label: string, findings: string[]): void {
  if (typeof iconObj !== "object" || iconObj === null || Array.isArray(iconObj)) {
    findings.push(`${label}: missing icon map`);
    return;
  }
  const map = iconObj as Record<string, unknown>;
  for (const size of REQUIRED_ICON_SIZES) {
    const key = String(size);
    const expected = `icons/icon-${size}.png`;
    if (map[key] !== expected) {
      findings.push(`${label}[${key}]: expected "${expected}", got ${JSON.stringify(map[key])}`);
    }
  }
}

export function validateTargetManifest(
  manifest: Readonly<Record<string, unknown>>,
  rawJson: string,
  target: BrowserTarget,
  label: string,
  options: { readonly distRelative?: boolean } = {},
): string[] {
  const findings: string[] = [];
  const spec = TARGET_MANIFEST_SPECS[target];
  const distRelative = options.distRelative ?? true;
  const expectedPrefix = distRelative ? "" : "dist/";

  if (manifest["manifest_version"] !== 3) {
    findings.push(`${label}: manifest_version must be 3`);
  }

  if (spec.minimumChromeVersion !== null) {
    if (manifest["minimum_chrome_version"] !== spec.minimumChromeVersion) {
      findings.push(`${label}: minimum_chrome_version must be "${spec.minimumChromeVersion}"`);
    }
  } else if (Object.prototype.hasOwnProperty.call(manifest, "minimum_chrome_version")) {
    findings.push(`${label}: minimum_chrome_version must not be set for ${target}`);
  }

  if (spec.gecko !== null) {
    const bss = manifest["browser_specific_settings"];
    const gecko =
      typeof bss === "object" && bss !== null && !Array.isArray(bss)
        ? (bss as Record<string, unknown>)["gecko"]
        : undefined;
    const geckoRec =
      typeof gecko === "object" && gecko !== null && !Array.isArray(gecko)
        ? (gecko as Record<string, unknown>)
        : undefined;
    if (!geckoRec || geckoRec["id"] !== spec.gecko.id) {
      findings.push(`${label}: browser_specific_settings.gecko.id must be "${spec.gecko.id}"`);
    }
    if (!geckoRec || geckoRec["strict_min_version"] !== spec.gecko.strictMinVersion) {
      findings.push(
        `${label}: browser_specific_settings.gecko.strict_min_version must be "${spec.gecko.strictMinVersion}"`,
      );
    }
  } else if (Object.prototype.hasOwnProperty.call(manifest, "browser_specific_settings")) {
    findings.push(`${label}: browser_specific_settings must not be set for ${target}`);
  }

  if (spec.incognito !== null) {
    if (manifest["incognito"] !== spec.incognito) {
      findings.push(`${label}: incognito must be "${spec.incognito}"`);
    }
  } else if (Object.prototype.hasOwnProperty.call(manifest, "incognito")) {
    findings.push(`${label}: incognito key must be omitted for ${target}`);
  }

  const perms = Array.isArray(manifest["permissions"])
    ? manifest["permissions"].filter((p): p is string => typeof p === "string").sort()
    : [];
  const expectedPerms = [...spec.permissions].sort();
  if (JSON.stringify(perms) !== JSON.stringify(expectedPerms)) {
    findings.push(
      `${label}: permissions for ${target} must be exactly ${JSON.stringify(expectedPerms)}, got ${JSON.stringify(perms)}`,
    );
  }

  const optPerms = Array.isArray(manifest["optional_permissions"])
    ? manifest["optional_permissions"].filter((p): p is string => typeof p === "string").sort()
    : [];
  const expectedOptPerms = [...spec.optionalPermissions].sort();
  if (JSON.stringify(optPerms) !== JSON.stringify(expectedOptPerms)) {
    findings.push(
      `${label}: optional_permissions for ${target} must be exactly ${JSON.stringify(expectedOptPerms)}, got ${JSON.stringify(optPerms)}`,
    );
  }

  const cspObj = manifest["content_security_policy"];
  const csp =
    typeof cspObj === "object" && cspObj !== null && !Array.isArray(cspObj)
      ? (cspObj as Record<string, unknown>)["extension_pages"]
      : undefined;
  if (csp !== EXPECTED_EXTENSION_CSP) {
    findings.push(`${label}: content_security_policy.extension_pages must be "${EXPECTED_EXTENSION_CSP}"`);
  }

  const bgObj = manifest["background"];
  const bg =
    typeof bgObj === "object" && bgObj !== null && !Array.isArray(bgObj)
      ? (bgObj as Record<string, unknown>)
      : undefined;
  if (!bg || bg["type"] !== "module") {
    findings.push(`${label}: background.type must be "module"`);
  }
  if (spec.backgroundMode === "scripts") {
    const scripts = bg?.["scripts"];
    const expectedScripts = [`${expectedPrefix}background.js`];
    if (JSON.stringify(scripts) !== JSON.stringify(expectedScripts)) {
      findings.push(`${label}: background.scripts must be ${JSON.stringify(expectedScripts)}`);
    }
    if (bg && Object.prototype.hasOwnProperty.call(bg, "service_worker")) {
      findings.push(`${label}: Firefox MV3 background must not declare service_worker`);
    }
  } else {
    const expectedWorker = `${expectedPrefix}background.js`;
    if (bg?.["service_worker"] !== expectedWorker) {
      findings.push(`${label}: background.service_worker must be "${expectedWorker}"`);
    }
    if (bg && Object.prototype.hasOwnProperty.call(bg, "scripts")) {
      findings.push(`${label}: ${target} MV3 background must not declare scripts`);
    }
  }

  const action = manifest["action"];
  const actionRec =
    typeof action === "object" && action !== null && !Array.isArray(action)
      ? (action as Record<string, unknown>)
      : undefined;
  if (actionRec?.["default_popup"] !== `${expectedPrefix}popup.html`) {
    findings.push(`${label}: action.default_popup must be "${expectedPrefix}popup.html"`);
  }

  const optionsUi = manifest["options_ui"];
  const optionsRec =
    typeof optionsUi === "object" && optionsUi !== null && !Array.isArray(optionsUi)
      ? (optionsUi as Record<string, unknown>)
      : undefined;
  if (optionsRec?.["page"] !== `${expectedPrefix}options.html`) {
    findings.push(`${label}: options_ui.page must be "${expectedPrefix}options.html"`);
  }

  validateIconMap(manifest["icons"], `${label}.icons`, findings);
  validateIconMap(actionRec?.["default_icon"], `${label}.action.default_icon`, findings);

  for (const forbiddenKey of FORBIDDEN_MANIFEST_KEYS) {
    if (Object.prototype.hasOwnProperty.call(manifest, forbiddenKey)) {
      findings.push(`${label}: forbidden manifest key "${forbiddenKey}" present`);
    }
  }
  for (const token of FORBIDDEN_MANIFEST_TOKENS) {
    if (rawJson.includes(token)) {
      findings.push(`${label}: forbidden token ${token} found`);
    }
  }

  return findings;
}
