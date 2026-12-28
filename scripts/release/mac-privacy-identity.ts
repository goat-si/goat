// The signing identity that saved macOS privacy grants depend on.

/**
 * The binaries that run as programs of their own on a Mac, with their signing identifier. macOS saves a person's
 * privacy choices (Removable Volumes, Full Disk Access, ...) for the path of such a program plus this requirement, so a
 * release signed with another identifier or team loses every saved grant and each Mac is asked again
 * (docs/design/macos-tcc-external-volumes.md).
 */
const MAC_PRIVACY_IDENTIFIERS: Readonly<Record<string, string>> = { "goat2-host": "goat2-host", hc: "dev.herdr.core" };

/** The requirement macOS stored with the grants for binaryName; null for a binary that has none of its own. */
export function macPrivacyRequirement(binaryName: string, team: string): string | null {
  const identifier = Object.hasOwn(MAC_PRIVACY_IDENTIFIERS, binaryName) ? MAC_PRIVACY_IDENTIFIERS[binaryName] : undefined;
  if (identifier === undefined) return null;
  return `identifier "${identifier}" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = "${team}"`;
}

export const MAC_PRIVACY_MISMATCH = "saved macOS privacy grants would not match this signature, so every Mac would be asked again";
