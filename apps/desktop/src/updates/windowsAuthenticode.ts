import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { resolveWindowsPowerShell } from "./windowsUpdateInstaller.ts";

export interface WindowsAuthenticodeDeps {
  readonly execFile: (
    file: string,
    args: readonly string[],
    env?: NodeJS.ProcessEnv,
  ) => Promise<{ readonly stdout: string; readonly stderr: string }>;
}

/**
 * PowerShell check run during background staging (W1) BEFORE `quitApp()`:
 * - Paths arrive strictly via child environment variables (never trailing `-Command` arguments,
 *   which Windows PowerShell 5.1 joins into the command text rather than binding `$args`).
 * - If the currently running executable is validly Authenticode-signed, requires the downloaded setup.exe
 *   to also have `Status === 'Valid'` and a matching certificate SimpleName/publisher (permitting
 *   certificate renewal / thumbprint rollover while rejecting unsigned or third-party-signed installers).
 * - Unsigned dev/local builds pass through to Ed25519 verification alone.
 */
const AUTHENTICODE_CHECK_SCRIPT = [
  "$ErrorActionPreference='Stop'",
  "$curPath=$env:GOAT_UPDATE_AUTH_CURRENT",
  "$setupPath=$env:GOAT_UPDATE_AUTH_SETUP",
  "Remove-Item Env:GOAT_UPDATE_AUTH_CURRENT,Env:GOAT_UPDATE_AUTH_SETUP -ErrorAction SilentlyContinue",
  "if ([string]::IsNullOrEmpty($curPath) -or [string]::IsNullOrEmpty($setupPath)) { throw 'missing authenticode paths' }",
  "$cur=Get-AuthenticodeSignature -LiteralPath $curPath",
  "if ($null -eq $cur -or $cur.Status -ne 'Valid') { [Console]::WriteLine('unsigned-current'); exit 0 }",
  "$setup=Get-AuthenticodeSignature -LiteralPath $setupPath",
  "if ($null -eq $setup -or $setup.Status -ne 'Valid') { [Console]::WriteLine('invalid-setup ' + [string]$setup.Status); exit 0 }",
  "function Get-Pub([object]$sig) { if ($null -eq $sig.SignerCertificate) { return '' }; $n=$sig.SignerCertificate.GetNameInfo([System.Security.Cryptography.X509Certificates.X509NameType]::SimpleName,$false); if (-not [string]::IsNullOrWhiteSpace($n)) { return $n.Trim() }; return [string]$sig.SignerCertificate.Subject }",
  "$curPub=Get-Pub $cur",
  "$setupPub=Get-Pub $setup",
  "if ($curPub -ne '' -and $setupPub -ne '' -and -not [string]::Equals($curPub, $setupPub, [StringComparison]::OrdinalIgnoreCase)) {",
  "  [Console]::WriteLine('publisher-mismatch ' + $setupPub + ' != ' + $curPub); exit 0",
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
    const childEnv: NodeJS.ProcessEnv = {};
    for (const [k, v] of Object.entries(env)) {
      if (v !== undefined) childEnv[k] = v;
    }
    childEnv["GOAT_UPDATE_AUTH_CURRENT"] = currentExe;
    childEnv["GOAT_UPDATE_AUTH_SETUP"] = setupPath;
    out = await deps.execFile(
      ps,
      [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        AUTHENTICODE_CHECK_SCRIPT,
      ],
      childEnv,
    );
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
