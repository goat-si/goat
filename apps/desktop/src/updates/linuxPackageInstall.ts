import { spawn } from "node:child_process";
import { createReadStream } from "node:fs";
import { lstat } from "node:fs/promises";
import { pipeline } from "node:stream/promises";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";

export function linuxAuthorizationEnv(source: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const result: NodeJS.ProcessEnv = { PATH: "/usr/bin:/bin" };
  for (const key of ["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"]) {
    if (source[key] !== undefined) result[key] = source[key];
  }
  return result;
}

export function linuxPackageHelper(execPath: string, bundleId: string | undefined): string | null {
  const name = bundleId === "si.goat.goat2" ? "goat2-desktop"
    : bundleId === "si.goat.goat2.nightly" ? "goat2-desktop-nightly" : null;
  return name !== null && execPath === `/opt/${name}/${name}` ? `/opt/${name}/install-update` : null;
}

/** The privileged helper verifies the stream again against its root-owned key before installing it. */
export async function installLinuxPackage(helper: string, file: string, signature: Buffer): Promise<void> {
  for (const path of ["/opt", helper.slice(0, helper.lastIndexOf("/")), helper]) {
    const info = await lstat(path).catch(() => { throw new UpdateDiagnostic("updateLinuxHelperUntrusted"); });
    if (info.isSymbolicLink() || info.uid !== 0 || (info.mode & 0o022) !== 0 ||
      (path === helper ? !info.isFile() : !info.isDirectory())) {
      throw new UpdateDiagnostic("updateLinuxHelperUntrusted");
    }
  }
  await runLinuxPackageInstaller(helper, file, signature);
}

export async function runLinuxPackageInstaller(helper: string, file: string, signature: Buffer, spawnProcess: typeof spawn = spawn, environment: NodeJS.ProcessEnv = process.env): Promise<void> {
  const child = spawnProcess("/usr/bin/pkexec", ["--disable-internal-agent", helper, signature.toString("base64")], { stdio: ["pipe", "ignore", "ignore"], env: linuxAuthorizationEnv(environment) });
  const result = new Promise<void>((resolve, reject) => {
    child.once("error", () => reject(new UpdateDiagnostic("updateLinuxInstallFailed")));
    child.once("close", (code) => code === 0 ? resolve() : reject(new UpdateDiagnostic(code === 126 ? "updateLinuxInstallCancelled" : "updateLinuxInstallFailed")));
  });
  const [exit, transfer] = await Promise.allSettled([result, pipeline(createReadStream(file), child.stdin)]);
  if (exit.status === "rejected") throw exit.reason;
  if (transfer.status === "rejected") throw new UpdateDiagnostic("updateLinuxInstallFailed");
}
