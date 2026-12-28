// The packs of this app version, read from the lock that is built into the signed bundle.
import lock from "../../office-packs.lock.json";
import type { OfficePackFileSpec } from "./officePackStore.ts";

export type OfficePackId = keyof typeof lock.packs;

const specs = new Map<string, OfficePackFileSpec>(
  Object.entries(lock.files).map(([name, file]) => {
    const encoding = file.encoding === "gzip" ? "gzip" : "identity";
    return [
      name,
      {
        name,
        asset: `${file.sha256}.${encoding === "gzip" ? "gz" : "bin"}`,
        sha256: file.sha256,
        bytes: file.bytes,
        downloadBytes: file.downloadBytes,
        encoding,
      },
    ];
  }),
);

export function officePackFile(name: string): OfficePackFileSpec {
  const spec = specs.get(name);
  if (!spec) throw new Error(`No Office viewer pack has a file named ${name}`);
  return spec;
}

export function officePackFiles(pack: OfficePackId): readonly OfficePackFileSpec[] {
  return lock.packs[pack].files.map(officePackFile);
}

/** Every content hash this app version uses, across packs. */
export const officePackHashes: ReadonlySet<string> = new Set([...specs.values()].map((file) => file.sha256));
