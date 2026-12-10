import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { resolveWindowsPowerShell } from "./windowsUpdateInstaller.ts";

export interface WindowsAuthenticodeDeps {
  readonly execFile: (file: string, args: readonly string[]) => Promise<{ readonly stdout: string; readonly stderr: string }>;
}

/**
 * PowerShell check run during background staging (W1) BEFORE `quitApp()`:
 * - If the currently running executable is validly Authenticode-signed, requires the downloaded setup.exe
 *   to also have `Status === 'Valid'` and a matching Subject CN/Publisher (permitting certificate renewal
 *   / thumbprint rollover while rejecting unsigned or third-party-signed installers).
 * - Unsigned dev/local builds pass through to Ed25519 verification alone.
 */
const AUTHENTICODE_CHECK_SCRIPT = [
  "$ErrorActionPreference='Stop'",
  "$cur=Get-AuthenticodeSignature -LiteralPath $args[0]",
  "if ($null -eq $cur -or $cur.Status -ne 'Valid') { [Console]::WriteLine('unsigned-current'); exit 0 }",
  "$setup=Get-AuthenticodeSignature -LiteralPath $args[1]",
  "if ($null -eq $setup -or $setup.Status -ne 'Valid') { [Console]::WriteLine('invalid-setup ' + [string]$setup.Status); exit 0 }",
  "$curSubj=if ($null -ne $cur.SignerCertificate) { [string]$cur.SignerCertificate.Subject } else { '' }",
  "$setupSubj=if ($null -ne $setup.SignerCertificate) { [string]$setup.SignerCertificate.Subject } else { '' }",
  "$curCn=if ($curSubj -match 'CN=([^,]+)') { $Matches[1].Trim() } else { $curSubj }",
  "$setupCn=if ($setupSubj -match 'CN=([^,]+)') { $Matches[1].Trim() } else { $setupSubj }",
  "if ($curCn -ne '' -and $setupCn -ne '' -and -not [string]::Equals($curCn, $setupCn, [StringComparison]::OrdinalIgnoreCase)) {",
  "  [Console]::WriteLine('publisher-mismatch ' + $setupCn + ' != ' + $curCn); exit 0",
  "}",
  "[Console]::WriteLine('valid')",
].join("; ");

export async function verifyWindowsInstallerAuthenticode(
  currentExe: string,
  setupPath: string,
  env: Readonly<Record<string, string | undefined>>,
  deps: WindowsAuthenticodeDeps,
): Promise<void> {
  const ps = resolveWindowsPowerShell(env);
  let out: { readonly stdout: string; readonly stderr: string };
  try {
    out = await deps.execFile(ps, [
      "-NoProfile",
      "-NonInteractive",
      "-Command",
      AUTHENTICODE_CHECK_SCRIPT,
      currentExe,
      setupPath,
    ]);
  } catch (error) {
    throw new UpdateDiagnostic("updateDiagnostic77", {
      v1: "could not verify the Windows installer signature before quitting: " + (error instanceof Error ? error.message : String(error)),
    });
  }
  const line = (out.stdout.split(/\r?\n/u).find((l) => l.trim().length > 0) ?? "").trim();
  if (line === "valid" || line === "unsigned-current") return;
  if (line.startsWith("invalid-setup ")) {
    throw new UpdateDiagnostic("updateDiagnostic77", {
      v1: `the Windows installer is not validly signed (${line.slice("invalid-setup ".length).trim()})`,
    });
  }
  if (line.startsWith("publisher-mismatch ")) {
    throw new UpdateDiagnostic("updateDiagnostic77", {
      v1: `the Windows installer is signed by a different publisher (${line.slice("publisher-mismatch ".length).trim()})`,
    });
  }
  throw new UpdateDiagnostic("updateDiagnostic77", {
    v1: "could not verify the Windows installer Authenticode signature",
  });
}
