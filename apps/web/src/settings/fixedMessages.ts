// The fixed English messages of modules that load with the entry (scopedHostSettings.ts, keybindingsStore.ts,
// remoteMcpClient.ts, media-gen/api.ts, ...) and of the theme importers. Those modules keep English, because no lazy
// catalog group loads with the entry, and the lazy screens translate it where they show it, as i18n/hostErrors.ts does.
import "../i18n/groups/providerSetup.ts";
import { englishWebText, webT, type WebLocale, type WebTranslationKey } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { registerSettingsTextLocalizer } from "./settingsTextLocalizer.ts";

/** Matched in this order, by their English catalog text: a sentence with a placeholder follows the fixed ones it covers. */
export const FIXED_MESSAGE_KEYS = [
  // settings/scopedHostSettings.ts, generalSnoozePrefs.ts
  "settings.general.toast.notSaved",
  "settings.memory.scoped.hostDidNotSave",
  "settings.scope.noLongerAvailable",
  "settings.scope.thisMachine",
  "providerSetup.savedOnSome",
  "providerSetup.savedOn",
  "providerSetup.waitingForSettings",
  "providerSetup.reconnectTo",
  "providerSetup.saveOnHostFailed",
  "providerSetup.saveOnFailed",
  "providerSetup.chooseOneMachine",
  "providerSetup.connectEnvironment",
  "providerSetup.notConnected",
  // keybindingsStore.ts
  "providerSetup.keyEmpty",
  "providerSetup.keyInvalid",
  "providerSetup.keyWhenInvalid",
  "providerSetup.keyRuleInvalid",
  "providerSetup.keyHostGone",
  "providerSetup.keyUnsupported",
  "providerSetup.keyNotSaved",
  "providerSetup.keyNoRoom",
  "providerSetup.keyMax",
  "providerSetup.keySaveFailed",
  // onboarding/phoneSignKeyBindsStore.ts
  "providerSetup.localHostGone",
  // fleet/remoteMcpClient.ts, fleet/fleetRuntimeClient.ts, fleet/fleetControlClient.ts
  "providerSetup.mcpStatusFailed",
  "providerSetup.mcpSettingsFailed",
  "providerSetup.tokenCreateFailed",
  "providerSetup.tokenRevokeFailed",
  "providerSetup.tokensRevokeFailed",
  "providerSetup.runtimeReadFailed",
  "providerSetup.routingSaveFailed",
  "providerSetup.manualApproval",
  // media-gen/api.ts
  "providerSetup.mediaNoHost",
  "providerSetup.requestFailed",
  // themeFileImport.ts, appearanceThemeImport.ts, vscodeThemeImport.ts
  "providerSetup.themeTooLarge",
  "providerSetup.themeJsonSyntax",
  "providerSetup.themeJsonAt",
  "providerSetup.themeRootObject",
  "providerSetup.themeColorsObject",
  "providerSetup.themeNoColors",
  "providerSetup.themeNativeColors",
  "providerSetup.themeContrast",
  "providerSetup.themeCssInvalid",
  "providerSetup.themeNotJson",
  "providerSetup.themeFileObject",
  "providerSetup.themeNoBackground",
  // openVsxThemes.ts
  "providerSetup.vsxMalformed",
  "providerSetup.vsxTimeout",
  "providerSetup.vsxSearchDown",
  "providerSetup.vsxLarge",
  "providerSetup.vsxUnreadable",
  "providerSetup.vsxSearchUnreadable",
  "providerSetup.vsxDetailsDown",
  "providerSetup.vsxTooLarge",
  "providerSetup.vsxDownload",
  "providerSetup.vsxNoManifest",
  "providerSetup.vsxManifestLarge",
  "providerSetup.vsxNoThemes",
  "providerSetup.vsxManyThemes",
  "providerSetup.vsxNoChecksum",
  "providerSetup.vsxChecksumResponse",
  "providerSetup.vsxChecksumInvalid",
  "providerSetup.vsxIntegrity",
  "providerSetup.vsxInstaller",
  "providerSetup.vsxOpen",
  "providerSetup.vsxMismatch",
  "providerSetup.vsxLicense",
  "providerSetup.vsxSomeFailed",
  "providerSetup.vsxIncompatible",
  "providerSetup.zipNoDirectory",
  "providerSetup.zipInvalidDirectory",
  "providerSetup.zipManyFiles",
  "providerSetup.zip64",
  "providerSetup.zipExpands",
  "providerSetup.zipRatio",
  "providerSetup.manifestNotJson",
  "providerSetup.manifestMissing",
] as const satisfies ReadonlyArray<WebTranslationKey>;

/** The placeholder values of `message` when it is `template` filled in, else null. */
function matchTemplate(template: string, message: string): Record<string, string> | null {
  const parts = template.split(/\{([A-Za-z0-9_]+)\}/u);
  const values: Record<string, string> = {};
  if (parts.length === 1) return template === message ? values : null;
  const first = parts[0] ?? "";
  const last = parts.at(-1) ?? "";
  if (!message.startsWith(first) || !message.endsWith(last)) return null;
  const end = message.length - last.length;
  let at = first.length;
  for (let index = 1; index < parts.length; index += 2) {
    const next = index + 1 === parts.length - 1 ? end : message.indexOf(parts[index + 1] ?? "", at);
    if (next <= at) return null;
    values[parts[index] ?? ""] = message.slice(at, next);
    at = next + (parts[index + 1] ?? "").length;
  }
  return values;
}

/** One of the fixed messages above, or a known host message, in the interface language. Other text comes back as it is. */
export function localizeFixedMessage(message: string, locale?: WebLocale): string {
  for (const key of FIXED_MESSAGE_KEYS) {
    const values = matchTemplate(englishWebText(key), message);
    if (values !== null) return webT(key, values, locale);
  }
  const notSaved = matchTemplate(englishWebText("providerSetup.notSavedOn"), message);
  if (notSaved !== null) {
    const reason = localizeFixedMessage(notSaved["reason"] ?? "", locale);
    return webT("providerSetup.notSavedOn", { ...notSaved, reason }, locale);
  }
  return localizeHostError(message, locale);
}

registerSettingsTextLocalizer(localizeFixedMessage);
