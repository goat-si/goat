// The name, version and icon inside the Windows desktop exe (#7235). Windows shows them in Task Manager, the volume
// mixer and "Open with"; Electron also reads ProductName from its own exe to name the Start Menu shortcut it writes the
// first time anything touches notifications (even Notification.isSupported()):
// shell/browser/notifications/win/windows_toast_activator.cc EnsureShortcut -> GetApplicationName. app.setName() does
// not reach that code, so an exe that still says "Electron" gets an Electron.lnk beside the installer's shortcut.
import { readFile, writeFile } from "node:fs/promises";
import { win32 } from "node:path";
import { Data, Resource } from "resedit";
import { loadWindowsResources } from "./windows-asar-integrity.ts";

/** Publisher the installer registers (scripts/release/windows-nsis-script.ts). */
export const WINDOWS_EXE_COMPANY = "GOAT";
/** The holder in LICENSE; Electron's own notice ships in its LICENSE files beside the exe. */
const WINDOWS_EXE_COPYRIGHT = "Copyright (c) 2026 goat-si contributors";
/** Electron's main icon group (IDR_MAINFRAME); shortcuts to the exe show it. */
const MAIN_ICON_GROUP = 1;
const ENGLISH_US = { lang: 1033, codepage: 1200 } as const;

export interface WindowsExeIdentityInput {
  /** Channel display name: also the name of the exe and of the installer's Start Menu shortcut. */
  readonly displayName: string;
  readonly version: string;
  readonly iconPath: string;
}

export interface WindowsExeIdentity {
  readonly productName: string | undefined;
  readonly fileDescription: string | undefined;
  readonly originalFilename: string | undefined;
  readonly productVersion: string | undefined;
  /** The PNG or bitmap bytes of every image in the main icon group. */
  readonly icons: readonly Buffer[];
}

/** Windows stores four 16-bit numbers; a nightly date does not fit one, so the prerelease part stays in the strings. */
export function windowsFileVersion(version: string): readonly [number, number, number, number] {
  const match = /^(\d+)\.(\d+)\.(\d+)(?:-|$)/u.exec(version);
  const parts = [match?.[1], match?.[2], match?.[3]].map(Number);
  const [major, minor, patch] = parts;
  if (major === undefined || minor === undefined || patch === undefined || parts.some((part) => !(part <= 0xffff))) {
    throw new Error("not a release version Windows can store: " + version);
  }
  return [major, minor, patch, 0];
}

async function iconImages(iconPath: string) {
  return Data.IconFile.from(await readFile(iconPath)).icons.map((item) => item.data);
}

/** Replaces the version strings and the main icon of a Windows Electron exe. Runs before fuses and signing. */
export async function stampWindowsExeIdentity(exePath: string, input: WindowsExeIdentityInput): Promise<void> {
  const images = await iconImages(input.iconPath);
  const { exe, res } = loadWindowsResources(await readFile(exePath));
  const info = Resource.VersionInfo.fromEntries(res.entries)[0] ?? Resource.VersionInfo.createEmpty();
  const stamped = info.getAllLanguagesForStringValues();
  const languages = stamped.length > 0 ? stamped : [ENGLISH_US];
  if (stamped.length === 0) info.lang = ENGLISH_US.lang;
  const [major, minor, patch, revision] = windowsFileVersion(input.version);
  for (const language of languages) {
    info.setFileVersion(major, minor, patch, revision, language.lang);
    info.setProductVersion(major, minor, patch, revision, language.lang);
    info.setStringValues(language, {
      CompanyName: WINDOWS_EXE_COMPANY,
      FileDescription: input.displayName,
      FileVersion: input.version,
      InternalName: input.displayName,
      LegalCopyright: WINDOWS_EXE_COPYRIGHT,
      OriginalFilename: input.displayName + ".exe",
      ProductName: input.displayName,
      ProductVersion: input.version,
    });
  }
  info.outputToResourceEntries(res.entries);
  Resource.IconGroupEntry.replaceIconsForResource(res.entries, MAIN_ICON_GROUP, ENGLISH_US.lang, images);
  res.outputResource(exe);
  await writeFile(exePath, Buffer.from(exe.generate()));
}

export async function readWindowsExeIdentity(exePath: string): Promise<WindowsExeIdentity> {
  const { res } = loadWindowsResources(await readFile(exePath));
  const info = Resource.VersionInfo.fromEntries(res.entries)[0];
  const language = info?.getAllLanguagesForStringValues()[0];
  const strings: Readonly<Record<string, string>> = info !== undefined && language !== undefined ? info.getStringValues(language) : {};
  const group = Resource.IconGroupEntry.fromEntries(res.entries).find((entry) => entry.id === MAIN_ICON_GROUP);
  return {
    productName: strings["ProductName"],
    fileDescription: strings["FileDescription"],
    originalFilename: strings["OriginalFilename"],
    productVersion: strings["ProductVersion"],
    icons: (group?.getIconItemsFromEntries(res.entries) ?? []).map((item) => Buffer.from(item.isIcon() ? item.generate() : item.bin)),
  };
}

/** What differs between the exe and the identity it must carry; empty when it is right. Version and icon when given. */
export async function windowsExeIdentityIssues(
  exePath: string,
  expected: Pick<WindowsExeIdentityInput, "displayName"> & Partial<WindowsExeIdentityInput>,
): Promise<string[]> {
  const name = win32.basename(exePath.replaceAll("/", "\\"));
  let identity: WindowsExeIdentity;
  try {
    identity = await readWindowsExeIdentity(exePath);
  } catch (error) {
    return [name + ": cannot read version resources: " + (error instanceof Error ? error.message : String(error))];
  }
  const issues: string[] = [];
  const check = (field: string, actual: string | undefined, want: string): void => {
    if (actual !== want) issues.push(name + ": " + field + ' is "' + (actual ?? "") + '", expected "' + want + '"');
  };
  check("ProductName", identity.productName, expected.displayName);
  check("FileDescription", identity.fileDescription, expected.displayName);
  check("OriginalFilename", identity.originalFilename, expected.displayName + ".exe");
  if (expected.version !== undefined) check("ProductVersion", identity.productVersion, expected.version);
  if (expected.iconPath !== undefined) {
    const want = (await iconImages(expected.iconPath)).map((item) => Buffer.from(item.isIcon() ? item.generate() : item.bin));
    if (want.length !== identity.icons.length || !want.every((image) => identity.icons.some((icon) => icon.equals(image)))) {
      issues.push(name + ": the main icon is not " + win32.basename(expected.iconPath.replaceAll("/", "\\")));
    }
  }
  return issues;
}
