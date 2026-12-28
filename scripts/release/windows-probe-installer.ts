/**
 * Gives a generated installer (windows-nsis-script.ts) names of its own, for a test that really installs on a person's
 * Windows account. The uninstall key alone is not enough: the URL scheme, the notification entries, the setup lock and
 * the login item carry the channel's names too, and a probe that writes them breaks the GOAT installed there. The user
 * PATH is left alone.
 */
export function isolateInstallerScript(nsi: string, probe: { readonly regKey: string; readonly id: string; readonly clsid: string }): string {
  const isolated = nsi
    .replace(/(CurrentVersion\\Uninstall\\)GOAT2(?:Nightly)?(?=")/gu, (_match, key: string) => key + probe.regKey)
    .replace(/si\.goat\.goat2(?:\.nightly)?(?=["\\]|\.setup)/gu, () => probe.id)
    .replace(/(Software\\Classes\\)goat2(?:-nightly)?(?=["\\])/gu, (_match, key: string) => key + probe.id)
    .replace(/(Software\\Classes\\CLSID\\)\{[0-9A-Fa-f-]{36}\}/gu, (_match, key: string) => key + probe.clsid)
    .replace(/^ *Call (?:un\.)?goat2_path_(?:add|remove)$/gmu, "  Nop");
  const clsids = [...isolated.matchAll(/CLSID\\(\{[0-9A-Fa-f-]{36}\})/gu)].map((match) => match[1]).filter((clsid) => clsid !== probe.clsid);
  const live = [...LIVE_NAMES.filter((name) => name.test(isolated)), ...clsids];
  if (live.length > 0) throw new Error("the probe installer still uses names of a real GOAT install: " + live.map(String).join(", "));
  return isolated;
}

const LIVE_NAMES: readonly RegExp[] = [
  /GOAT2Nightly/u,
  /Uninstall\\GOAT2"/u,
  /Classes\\goat2(?:-nightly)?["\\]/u,
  /si\.goat\.goat2(?:\.nightly)?(?:"|\\|\.setup)/u,
  /Call (?:un\.)?goat2_path_(?:add|remove)$/mu,
];
