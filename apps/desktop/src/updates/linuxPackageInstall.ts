import { spawn } from "node:child_process";
import { createReadStream } from "node:fs";
import { lstat } from "node:fs/promises";
import { pipeline } from "node:stream/promises";

export function linuxPackageHelper(execPath: string, bundleId: string | undefined): string | null {
  const name = bundleId === "si.goat.goat2" ? "goat2-desktop"
    : bundleId === "si.goat.goat2.nightly" ? "goat2-desktop-nightly" : null;
  return name !== null && execPath === `/opt/${name}/${name}` ? `/opt/${name}/install-update` : null;
}

/** The privileged helper verifies the stream again against its root-owned key before installing it. */
export async function installLinuxPackage(helper: string, file: string, signature: Buffer): Promise<void> {
  for (const path of ["/opt", helper.slice(0, helper.lastIndexOf("/")), helper]) {
    const info = await lstat(path);
    if (info.isSymbolicLink() || info.uid !== 0 || (info.mode & 0o022) !== 0 ||
      (path === helper ? !info.isFile() : !info.isDirectory())) {
      throw new Error("Debian update helper is not root-owned and protected.");
    }
  }
  const child = spawn("/usr/bin/pkexec", [helper, signature.toString("base64")], { stdio: ["pipe", "ignore", "ignore"] });
  const result = new Promise<void>((resolve, reject) => {
    child.once("error", reject);
    child.once("close", (code) => code === 0 ? resolve() : reject(new Error("Debian update was cancelled or failed.")));
  });
  const [exit, transfer] = await Promise.allSettled([result, pipeline(createReadStream(file), child.stdin)]);
  if (exit.status === "rejected") throw exit.reason;
  if (transfer.status === "rejected") throw transfer.reason;
}
