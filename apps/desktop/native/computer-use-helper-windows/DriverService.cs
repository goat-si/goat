using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Text.Json;

namespace Goat.ComputerUseHelper;

/// <summary>
/// Outcome of an OS-level <c>WinVerifyTrust</c> Authenticode check on an executable binary.
/// </summary>
public sealed record WinTrustResult(
    bool Trusted,
    int StatusCode,
    string Reason);

/// <summary>
/// Real Windows <c>wintrust.dll</c> <c>WinVerifyTrust</c> wrapper using
/// <c>WINTRUST_ACTION_GENERIC_VERIFY_V2</c>, <c>WTD_UI_NONE</c>, <c>WTD_REVOKE_WHOLECHAIN</c>,
/// <c>WTD_CHOICE_FILE</c>, and paired <c>WTD_STATEACTION_VERIFY</c> / <c>WTD_STATEACTION_CLOSE</c>
/// calls so state handles never leak.
/// </summary>
public static class WinTrustVerifier
{
    private static readonly Guid WinTrustActionGenericVerifyV2 =
        new(0x00AAC56B, 0xCD44, 0x11D0, 0x8C, 0xC2, 0x00, 0xC0, 0x4F, 0xC2, 0x95, 0xEE);

    private static readonly IntPtr InvalidHandleValue = new(-1);

    private const uint WtdUiNone = 2;
    private const uint WtdRevokeWholeChain = 1;
    private const uint WtdChoiceFile = 1;
    private const uint WtdStateActionVerify = 1;
    private const uint WtdStateActionClose = 2;
    private const uint WtdRevocationCheckChain = 0x00000040;

    public const int TrustENoSignature = unchecked((int)0x800B0100);
    public const int TrustEBadDigest = unchecked((int)0x80096010);
    public const int CertEUntrustedRoot = unchecked((int)0x800B0109);
    public const int CertERevoked = unchecked((int)0x800B010C);
    public const int CertEExpired = unchecked((int)0x800B0101);
    public const int CertEChaining = unchecked((int)0x800B010A);
    public const int TrustEExplicitDistrust = unchecked((int)0x800B0111);
    public const int CertERevocationFailure = unchecked((int)0x800B010E);

    public static WinTrustResult ClassifyWinTrustStatus(int status)
    {
        if (status == 0)
        {
            return new WinTrustResult(true, 0, "ok");
        }

        string reason = status switch
        {
            TrustENoSignature => "signature_missing",
            TrustEBadDigest => "signature_tampered",
            CertEUntrustedRoot => "untrusted_root",
            CertERevoked => "certificate_revoked",
            CertEExpired => "certificate_expired",
            CertEChaining => "chain_untrusted",
            TrustEExplicitDistrust => "certificate_distrusted",
            CertERevocationFailure => "revocation_check_failed",
            _ => $"wintrust_failed_0x{unchecked((uint)status):X8}",
        };

        return new WinTrustResult(false, status, reason);
    }

    public static WinTrustResult VerifyFile(string filePath)
    {
        if (string.IsNullOrWhiteSpace(filePath) || !File.Exists(filePath))
        {
            return new WinTrustResult(false, TrustENoSignature, "file_missing");
        }

        if (!OperatingSystem.IsWindows())
        {
            return new WinTrustResult(false, unchecked((int)0x80004001), "winverifytrust_unsupported_platform");
        }

        IntPtr filePathPtr = IntPtr.Zero;
        IntPtr fileInfoPtr = IntPtr.Zero;
        Guid actionId = WinTrustActionGenericVerifyV2;
        var trustData = new WINTRUST_DATA();
        bool verifyCalled = false;

        try
        {
            filePathPtr = Marshal.StringToCoTaskMemUni(filePath);
            var fileInfo = new WINTRUST_FILE_INFO
            {
                cbStruct = (uint)Marshal.SizeOf<WINTRUST_FILE_INFO>(),
                pcwszFilePath = filePathPtr,
                hFile = IntPtr.Zero,
                pgKnownSubject = IntPtr.Zero,
            };

            fileInfoPtr = Marshal.AllocCoTaskMem(Marshal.SizeOf<WINTRUST_FILE_INFO>());
            Marshal.StructureToPtr(fileInfo, fileInfoPtr, fDeleteOld: false);

            trustData = new WINTRUST_DATA
            {
                cbStruct = (uint)Marshal.SizeOf<WINTRUST_DATA>(),
                pPolicyCallbackData = IntPtr.Zero,
                pSIPClientData = IntPtr.Zero,
                dwUIChoice = WtdUiNone,
                fdwRevocationChecks = WtdRevokeWholeChain,
                dwUnionChoice = WtdChoiceFile,
                pFile = fileInfoPtr,
                dwStateAction = WtdStateActionVerify,
                hWVTStateData = IntPtr.Zero,
                pwszURLReference = IntPtr.Zero,
                // Standard Authenticode lifetime validation: WTD_LIFETIME_SIGNING_FLAG (0x800) is
                // intentionally NOT set so validly timestamped signatures remain trusted after leaf
                // certificate expiration.
                dwProvFlags = WtdRevocationCheckChain,
                dwUIContext = 0,
                pSignatureSettings = IntPtr.Zero,
            };

            int status = WinVerifyTrust(InvalidHandleValue, ref actionId, ref trustData);
            verifyCalled = true;
            return ClassifyWinTrustStatus(status);
        }
        finally
        {
            if (verifyCalled && trustData.hWVTStateData != IntPtr.Zero)
            {
                trustData.dwStateAction = WtdStateActionClose;
                _ = WinVerifyTrust(InvalidHandleValue, ref actionId, ref trustData);
            }

            if (fileInfoPtr != IntPtr.Zero)
            {
                Marshal.FreeCoTaskMem(fileInfoPtr);
            }

            if (filePathPtr != IntPtr.Zero)
            {
                Marshal.FreeCoTaskMem(filePathPtr);
            }
        }
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct WINTRUST_FILE_INFO
    {
        public uint cbStruct;
        public IntPtr pcwszFilePath;
        public IntPtr hFile;
        public IntPtr pgKnownSubject;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct WINTRUST_DATA
    {
        public uint cbStruct;
        public IntPtr pPolicyCallbackData;
        public IntPtr pSIPClientData;
        public uint dwUIChoice;
        public uint fdwRevocationChecks;
        public uint dwUnionChoice;
        public IntPtr pFile;
        public uint dwStateAction;
        public IntPtr hWVTStateData;
        public IntPtr pwszURLReference;
        public uint dwProvFlags;
        public uint dwUIContext;
        public IntPtr pSignatureSettings;
    }

    [DllImport("wintrust.dll", ExactSpelling = true, SetLastError = false)]
    private static extern int WinVerifyTrust(
        IntPtr hwnd,
        ref Guid pgActionID,
        ref WINTRUST_DATA pWVTData);
}

/// <summary>
/// Certificate metadata extracted from an Authenticode signature for policy verification.
/// </summary>
public sealed record AuthenticodeCertificateEvidence(
    string SubjectDistinguishedName,
    string LeafThumbprint,
    string RootThumbprint,
    IReadOnlyList<string> EnhancedKeyUsageOids,
    bool ChainTrusted,
    bool NotExpiredOrTimestamped,
    bool Revoked,
    bool WinTrustVerified = true);

public sealed record AuthenticodeVerificationResult(
    bool Accepted,
    string Reason,
    string? MatchedPublisher = null);

/// <summary>
/// Authenticode and optional SHA-256 verification policy for bundled <c>cua-driver.exe</c>
/// binaries. Always runs <c>WinVerifyTrust</c> first so tampered or invalid signatures
/// (<c>TRUST_E_BAD_DIGEST</c>, untrusted roots, revoked certificates, untimestamped expired
/// certificates) are rejected in every mode. When signed binaries pass <c>WinVerifyTrust</c>,
/// validates Code Signing EKU (<c>1.3.6.1.5.5.7.3.3</c>), chain trust, timestamped leaf lifetime,
/// and any configured publisher subject DNs without pinning a single expiring leaf thumbprint.
/// Unsigned binaries (<c>TRUST_E_NOSIGNATURE</c>) fail closed by default (<see cref="RequireSigned"/>
/// defaults to <c>true</c>) and are accepted only when a valid pinned SHA-256 digest is explicitly
/// configured without strict signed mode or publisher constraints.
/// </summary>
public sealed class AuthenticodePolicy
{
    public const string CodeSigningEkuOid = "1.3.6.1.5.5.7.3.3";

    private readonly HashSet<string> _allowedSubjects;
    private readonly HashSet<string> _allowedRootThumbprints;
    private readonly bool _requireSigned;
    private readonly string? _expectedSha256;
    private readonly bool _hasInvalidSha256Config;
    private readonly Func<string, WinTrustResult> _verifyWinTrust;
    private readonly Func<string, AuthenticodeCertificateEvidence?>? _extractEvidence;
    private readonly Func<string, string>? _computeFileSha256;

    public bool RequireSigned => _requireSigned;
    public IReadOnlyCollection<string> AllowedSubjects => _allowedSubjects;
    public string? ExpectedSha256 => _expectedSha256;

    public AuthenticodePolicy(
        IEnumerable<string>? allowedSubjects = null,
        IEnumerable<string>? allowedRootThumbprints = null,
        bool? requireSigned = null,
        string? expectedSha256 = null,
        Func<string, WinTrustResult>? verifyWinTrust = null,
        Func<string, AuthenticodeCertificateEvidence?>? extractEvidence = null,
        Func<string, string>? computeFileSha256 = null)
    {
        _allowedSubjects = new HashSet<string>(
            (allowedSubjects ?? Array.Empty<string>())
                .Select(NormalizeDistinguishedName)
                .Where(s => s.Length > 0),
            StringComparer.OrdinalIgnoreCase);

        _allowedRootThumbprints = new HashSet<string>(
            (allowedRootThumbprints ?? Array.Empty<string>())
                .Select(NormalizeThumbprint)
                .Where(t => t.Length > 0),
            StringComparer.OrdinalIgnoreCase);

        bool hasExpectedSha256 = !string.IsNullOrWhiteSpace(expectedSha256);
#if DEBUG
        _requireSigned = requireSigned ?? (!hasExpectedSha256 || _allowedSubjects.Count > 0 || _allowedRootThumbprints.Count > 0);
#else
        _ = hasExpectedSha256;
        _requireSigned = requireSigned ?? true;
#endif

        if (!string.IsNullOrWhiteSpace(expectedSha256))
        {
            string? normalized = NormalizeSha256(expectedSha256);
            if (normalized is null)
            {
                _expectedSha256 = null;
                _hasInvalidSha256Config = true;
            }
            else
            {
                _expectedSha256 = normalized;
                _hasInvalidSha256Config = false;
            }
        }
        else
        {
            _expectedSha256 = null;
            _hasInvalidSha256Config = false;
        }

        _verifyWinTrust = verifyWinTrust ?? WinTrustVerifier.VerifyFile;
        _extractEvidence = extractEvidence;
        _computeFileSha256 = computeFileSha256;
    }

    public static AuthenticodePolicy CreateDefaultPolicy(
        IEnumerable<string>? allowedSubjects = null,
        IEnumerable<string>? allowedRootThumbprints = null,
        bool? requireSigned = null,
        string? expectedSha256 = null,
        Func<string, WinTrustResult>? verifyWinTrust = null,
        Func<string, AuthenticodeCertificateEvidence?>? extractEvidence = null,
        Func<string, string>? computeFileSha256 = null) =>
        new(
            allowedSubjects: allowedSubjects,
            allowedRootThumbprints: allowedRootThumbprints,
            requireSigned: requireSigned,
            expectedSha256: expectedSha256,
            verifyWinTrust: verifyWinTrust,
            extractEvidence: extractEvidence,
            computeFileSha256: computeFileSha256);

    /// <summary>
    /// Evaluates X.509 chain status flags after <c>WinVerifyTrust</c> completes.
    /// When <paramref name="winTrustVerified"/> is true (standard Authenticode verification with
    /// <c>WTD_LIFETIME_SIGNING_FLAG</c> unset), <see cref="X509ChainStatusFlags.NotTimeValid"/> on
    /// an expired leaf certificate is accepted because <c>WinVerifyTrust</c> has already verified
    /// that the signature carries a valid trusted timestamp.
    /// </summary>
    public static (bool ChainTrusted, bool NotExpiredOrTimestamped, bool Revoked) EvaluateChainForTimestampedTrust(
        IReadOnlyList<X509ChainStatusFlags> statusFlags,
        bool winTrustVerified)
    {
        bool revoked = statusFlags.Any(f => f.HasFlag(X509ChainStatusFlags.Revoked));
        bool timeInvalid = statusFlags.Any(f =>
            f.HasFlag(X509ChainStatusFlags.NotTimeValid) ||
            f.HasFlag(X509ChainStatusFlags.NotTimeNested));

        const X509ChainStatusFlags timestampedTimeFlags =
            X509ChainStatusFlags.NotTimeValid | X509ChainStatusFlags.NotTimeNested;

        bool otherErrors = statusFlags.Any(f => (f & ~timestampedTimeFlags) != X509ChainStatusFlags.NoError);

        if (winTrustVerified)
        {
            return (
                ChainTrusted: !revoked && !otherErrors,
                NotExpiredOrTimestamped: true,
                Revoked: revoked);
        }

        return (
            ChainTrusted: !revoked && !timeInvalid && !otherErrors,
            NotExpiredOrTimestamped: !timeInvalid,
            Revoked: revoked);
    }

    /// <summary>
    /// Verifies Authenticode evidence across certificate renewals: a renewed leaf certificate with
    /// a brand-new thumbprint is accepted as long as <c>WinVerifyTrust</c>, Code Signing EKU,
    /// trusted certificate chain, and any configured publisher identity remain valid.
    /// </summary>
    public AuthenticodeVerificationResult Verify(AuthenticodeCertificateEvidence? evidence)
    {
        if (evidence is null)
        {
            return new AuthenticodeVerificationResult(false, "signature_missing");
        }

        if (!evidence.WinTrustVerified)
        {
            return new AuthenticodeVerificationResult(false, "wintrust_unverified");
        }

        if (evidence.Revoked)
        {
            return new AuthenticodeVerificationResult(false, "certificate_revoked");
        }

        if (!evidence.NotExpiredOrTimestamped)
        {
            return new AuthenticodeVerificationResult(false, "certificate_expired");
        }

        if (!evidence.ChainTrusted)
        {
            return new AuthenticodeVerificationResult(false, "chain_untrusted");
        }

        bool hasCodeSigningEku = evidence.EnhancedKeyUsageOids.Any(
            oid => string.Equals(oid?.Trim(), CodeSigningEkuOid, StringComparison.Ordinal));
        if (!hasCodeSigningEku)
        {
            return new AuthenticodeVerificationResult(false, "missing_code_signing_eku");
        }

        if (_allowedRootThumbprints.Count > 0)
        {
            string normalizedRoot = NormalizeThumbprint(evidence.RootThumbprint);
            if (!_allowedRootThumbprints.Contains(normalizedRoot))
            {
                return new AuthenticodeVerificationResult(false, "untrusted_root");
            }
        }

        string normalizedSubject = NormalizeDistinguishedName(evidence.SubjectDistinguishedName);
        if (_allowedSubjects.Count > 0 &&
            (normalizedSubject.Length == 0 || !_allowedSubjects.Contains(normalizedSubject)))
        {
            return new AuthenticodeVerificationResult(false, "publisher_mismatch");
        }

        return new AuthenticodeVerificationResult(
            true,
            "ok",
            normalizedSubject.Length > 0 ? normalizedSubject : null);
    }

    /// <summary>
    /// Verifies an executable with <c>WinVerifyTrust</c> FIRST so tampered binaries, broken hashes,
    /// untrusted roots, revoked certs, and untimestamped expired certs are ALWAYS rejected.
    /// Unsigned binaries (<c>TRUST_E_NOSIGNATURE</c>) fail closed unless a pinned SHA-256 digest
    /// is configured with <see cref="RequireSigned"/> disabled.
    /// </summary>
    public AuthenticodeVerificationResult VerifySignedFile(string filePath)
    {
        if (string.IsNullOrWhiteSpace(filePath) || !File.Exists(filePath))
        {
            return new AuthenticodeVerificationResult(false, "file_missing");
        }

        WinTrustResult trust = _verifyWinTrust(filePath);
        if (!trust.Trusted)
        {
            if (trust.StatusCode == WinTrustVerifier.TrustENoSignature)
            {
#if DEBUG
                if (_requireSigned)
                {
                    return new AuthenticodeVerificationResult(false, "unsigned_driver");
                }

                if (_hasInvalidSha256Config)
                {
                    return new AuthenticodeVerificationResult(false, "invalid_sha256_config");
                }

                if (_expectedSha256 is not null)
                {
                    return VerifyFileSha256(filePath);
                }
#endif
                return new AuthenticodeVerificationResult(false, "unsigned_driver");
            }

            return new AuthenticodeVerificationResult(false, trust.Reason);
        }

        AuthenticodeVerificationResult certResult;
        try
        {
            AuthenticodeCertificateEvidence? evidence = _extractEvidence is not null
                ? _extractEvidence(filePath)
                : ExtractCertificateEvidence(filePath, winTrustVerified: true);

            certResult = Verify(evidence);
        }
        catch (Exception)
        {
            return new AuthenticodeVerificationResult(false, "signature_unreadable");
        }

        if (!certResult.Accepted)
        {
            return certResult;
        }

        if (_hasInvalidSha256Config)
        {
            return new AuthenticodeVerificationResult(false, "invalid_sha256_config");
        }

        if (_expectedSha256 is not null)
        {
            AuthenticodeVerificationResult shaResult = VerifyFileSha256(filePath);
            if (!shaResult.Accepted)
            {
                return shaResult;
            }
        }

        return certResult;
    }

    private AuthenticodeVerificationResult VerifyFileSha256(string filePath)
    {
        if (_hasInvalidSha256Config || _expectedSha256 is null)
        {
            return new AuthenticodeVerificationResult(false, "invalid_sha256_config");
        }

        try
        {
            string actualRaw = _computeFileSha256 is not null
                ? _computeFileSha256(filePath)
                : ComputeFileSha256(filePath);
            string? actual = NormalizeSha256(actualRaw);
            if (actual is null)
            {
                return new AuthenticodeVerificationResult(false, "sha256_unreadable");
            }

            byte[] expectedBytes = Convert.FromHexString(_expectedSha256);
            byte[] actualBytes = Convert.FromHexString(actual);
            if (!CryptographicOperations.FixedTimeEquals(expectedBytes, actualBytes))
            {
                return new AuthenticodeVerificationResult(false, "sha256_mismatch");
            }

            return new AuthenticodeVerificationResult(true, "unsigned_sha256_verified");
        }
        catch (Exception)
        {
            return new AuthenticodeVerificationResult(false, "sha256_unreadable");
        }
    }

    public static string ComputeFileSha256(string filePath)
    {
        using FileStream stream = File.OpenRead(filePath);
        byte[] hash = SHA256.HashData(stream);
        return Convert.ToHexString(hash);
    }

    public static string? NormalizeSha256(string? digest)
    {
        if (string.IsNullOrWhiteSpace(digest))
        {
            return null;
        }

        string trimmed = digest.Trim();
        if (trimmed.StartsWith("sha256:", StringComparison.OrdinalIgnoreCase))
        {
            trimmed = trimmed["sha256:".Length..].Trim();
        }

        if (trimmed.Length != 64)
        {
            return null;
        }

        foreach (char ch in trimmed)
        {
            if (!Uri.IsHexDigit(ch))
            {
                return null;
            }
        }

        return trimmed.ToUpperInvariant();
    }

    private static AuthenticodeCertificateEvidence ExtractCertificateEvidence(string filePath, bool winTrustVerified)
    {
        #pragma warning disable SYSLIB0057
        using var rawCert = X509Certificate.CreateFromSignedFile(filePath);
        #pragma warning restore SYSLIB0057
        using var cert = new X509Certificate2(rawCert);
        using var chain = new X509Chain();
        chain.ChainPolicy.RevocationMode = X509RevocationMode.Online;
        chain.ChainPolicy.RevocationFlag = X509RevocationFlag.ExcludeRoot;
        // WinVerifyTrust (without WTD_LIFETIME_SIGNING_FLAG) has already verified either current
        // validity or a valid trusted Authenticode timestamp, so an expired leaf is allowed here.
        chain.ChainPolicy.VerificationFlags = winTrustVerified
            ? X509VerificationFlags.IgnoreNotTimeValid | X509VerificationFlags.IgnoreNotTimeNested
            : X509VerificationFlags.NoFlag;
        chain.ChainPolicy.ApplicationPolicy.Add(new Oid(CodeSigningEkuOid));

        bool chainBuilt = chain.Build(cert);
        X509ChainStatusFlags[] statusFlags = chain.ChainStatus.Select(s => s.Status).ToArray();
        var eval = EvaluateChainForTimestampedTrust(statusFlags, winTrustVerified);

        string rootThumbprint = chain.ChainElements.Count > 0
            ? chain.ChainElements[^1].Certificate.Thumbprint
            : string.Empty;

        var ekus = new List<string>();
        foreach (X509Extension extension in cert.Extensions)
        {
            if (extension is X509EnhancedKeyUsageExtension ekuExt)
            {
                foreach (Oid oid in ekuExt.EnhancedKeyUsages)
                {
                    if (!string.IsNullOrEmpty(oid.Value))
                    {
                        ekus.Add(oid.Value);
                    }
                }
            }
        }

        return new AuthenticodeCertificateEvidence(
            SubjectDistinguishedName: cert.Subject,
            LeafThumbprint: cert.Thumbprint,
            RootThumbprint: rootThumbprint,
            EnhancedKeyUsageOids: ekus,
            ChainTrusted: chainBuilt && eval.ChainTrusted,
            NotExpiredOrTimestamped: eval.NotExpiredOrTimestamped,
            Revoked: eval.Revoked,
            WinTrustVerified: winTrustVerified);
    }

    public static string NormalizeDistinguishedName(string? dn)
    {
        if (string.IsNullOrWhiteSpace(dn))
        {
            return string.Empty;
        }

        string[] parts = dn.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        Array.Sort(parts, StringComparer.OrdinalIgnoreCase);
        return string.Join(", ", parts);
    }

    public static string NormalizeThumbprint(string? thumbprint)
    {
        if (string.IsNullOrWhiteSpace(thumbprint))
        {
            return string.Empty;
        }

        return new string(thumbprint.Where(Uri.IsHexDigit).ToArray()).ToUpperInvariant();
    }
}

/// <summary>
/// Resolves the active Authenticode and optional SHA-256 driver verification policy for helper
/// startup. <c>WinVerifyTrust</c> is ALWAYS enabled by default so tampered or broken signatures are
/// rejected; publisher allowlists (<see cref="PublishersEnvVar"/>), strict signed mode
/// (<see cref="RequireSignedFlag"/> / <see cref="RequireSignedEnvVar"/>), and pinned SHA-256
/// digests (<see cref="DriverSha256EnvVar"/>) are configurable without hardcoded third-party names.
/// </summary>
public static class DriverVerificationConfig
{
    public const string DevOptOutFlag = "--allow-unsigned-driver-dev";
    public const string DevOptOutEnvVar = "GOAT2_ALLOW_UNSIGNED_DRIVER_DEV";
    public const string RequireSignedFlag = "--require-signed-driver";
    public const string RequireSignedEnvVar = "GOAT2_CUA_REQUIRE_SIGNED_DRIVER";
    public const string PublishersEnvVar = "GOAT2_CUA_WINDOWS_PUBLISHERS";
    public const string DriverSha256EnvVar = "GOAT2_CUA_DRIVER_SHA256";

    private static bool IsTruthyEnv(string? raw) =>
        string.Equals(raw?.Trim(), "1", StringComparison.Ordinal) ||
        string.Equals(raw?.Trim(), "true", StringComparison.OrdinalIgnoreCase);

    public static bool IsDevOptOutEnabled(string[] args, Func<string, string?>? getEnvironmentVariable = null)
    {
#if DEBUG
        if (args.Contains(DevOptOutFlag, StringComparer.Ordinal))
        {
            return true;
        }

        Func<string, string?> readEnv = getEnvironmentVariable ?? Environment.GetEnvironmentVariable;
        return IsTruthyEnv(readEnv(DevOptOutEnvVar));
#else
        _ = args;
        _ = getEnvironmentVariable;
        return false;
#endif
    }

    public static bool IsRequireSignedEnabled(string[] args, Func<string, string?>? getEnvironmentVariable = null)
    {
        if (args.Contains(RequireSignedFlag, StringComparer.Ordinal))
        {
            return true;
        }

        Func<string, string?> readEnv = getEnvironmentVariable ?? Environment.GetEnvironmentVariable;
        return IsTruthyEnv(readEnv(RequireSignedEnvVar));
    }

    public static IReadOnlyList<string> ParseAllowedPublishers(string? raw)
    {
        if (string.IsNullOrWhiteSpace(raw))
        {
            return Array.Empty<string>();
        }

        return raw
            .Split(';', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
            .Where(entry => entry.Length > 0)
            .ToArray();
    }

    public static AuthenticodePolicy? ResolvePolicy(
        string[] args,
        Func<string, string?>? getEnvironmentVariable = null,
        Func<string, WinTrustResult>? verifyWinTrust = null,
        Func<string, AuthenticodeCertificateEvidence?>? extractEvidence = null,
        Func<string, string>? computeFileSha256 = null)
    {
        Func<string, string?> readEnv = getEnvironmentVariable ?? Environment.GetEnvironmentVariable;
#if DEBUG
        if (IsDevOptOutEnabled(args, readEnv))
        {
            return null;
        }
#endif

        IReadOnlyList<string> allowedPublishers = ParseAllowedPublishers(readEnv(PublishersEnvVar));
        string? expectedSha256 = readEnv(DriverSha256EnvVar);
#if DEBUG
        bool hasExpectedSha256 = !string.IsNullOrWhiteSpace(expectedSha256);
        bool requireSigned = !hasExpectedSha256 || allowedPublishers.Count > 0 || IsRequireSignedEnabled(args, readEnv);
#else
        bool requireSigned = true;
#endif

        return AuthenticodePolicy.CreateDefaultPolicy(
            allowedSubjects: allowedPublishers,
            requireSigned: requireSigned,
            expectedSha256: expectedSha256,
            verifyWinTrust: verifyWinTrust,
            extractEvidence: extractEvidence,
            computeFileSha256: computeFileSha256);
    }
}

public sealed record HelperReadinessReport(
    bool Ready,
    bool Accessibility,
    bool ScreenRecording,
    bool InputMonitoring,
    bool ScreenLocked,
    bool SecureDesktopActive,
    string StatusCode,
    string? DiagnosticReason);

/// <summary>
/// Windows computer-use helper service: emits protocol version 1 hello on startup, handles
/// structured readiness/grant queries, validates bundled driver Authenticode signatures with
/// certificate-renewal acceptance, and monitors desktop lock / UAC secure-desktop state.
/// </summary>
public sealed class DriverService : IDisposable
{
    public const int ProtocolVersion = 1;

    private readonly string _version;
    private readonly string _driverPath;
    private readonly AuthenticodePolicy? _driverPolicy;
    private readonly Func<DesktopSafetyState> _readDesktopSafety;
    private readonly Func<bool> _hasInteractiveWindowStation;
    private readonly Action<string> _emitLine;
    private readonly object _watchLock = new();

    private string? _watchId;
    private DesktopSafetyState? _lastSafetyState;
    private long _watchGeneration;
    private bool _disposed;
    private CancellationTokenSource? _watchTimerCancellation;
    private TaskCompletionSource _watchActive = new(TaskCreationOptions.RunContinuationsAsynchronously);

    public bool HasActiveWatch { get { lock (_watchLock) return _watchId is not null; } }

    public Task WaitForWatchActiveAsync(CancellationToken cancellationToken)
    {
        lock (_watchLock)
        {
            if (_disposed)
            {
                return Task.FromCanceled(
                    cancellationToken.IsCancellationRequested
                        ? cancellationToken
                        : new CancellationToken(canceled: true));
            }
            return _watchActive.Task.WaitAsync(cancellationToken);
        }
    }

    public async Task<bool> WaitForWatchPollAsync(CancellationToken cancellationToken)
    {
        Task delay;
        lock (_watchLock)
        {
            if (_watchTimerCancellation is null) return false;
            delay = Task.Delay(TimeSpan.FromMilliseconds(250), _watchTimerCancellation.Token);
        }
        try
        {
            await delay.WaitAsync(cancellationToken).ConfigureAwait(false);
            return true;
        }
        catch (OperationCanceledException) when (!cancellationToken.IsCancellationRequested)
        {
            return false;
        }
    }

    public DriverService(
        string version,
        string driverPath,
        Action<string> emitLine,
        AuthenticodePolicy? driverPolicy = null,
        Func<DesktopSafetyState>? readDesktopSafety = null,
        Func<bool>? hasInteractiveWindowStation = null)
    {
        _version = version;
        _driverPath = driverPath;
        _emitLine = emitLine;
        _driverPolicy = driverPolicy;
        _readDesktopSafety = readDesktopSafety ?? DesktopSafetyProbe.ReadCurrent;
        _hasInteractiveWindowStation = hasInteractiveWindowStation ?? (() => Environment.UserInteractive);
    }

    public void EmitHello()
    {
        var hello = new
        {
            type = "hello",
            protocol = ProtocolVersion,
            pid = Environment.ProcessId,
            platform = "windows",
            features = new[] { "watch", "permissions", "escapeStop", "certRenewal" },
            version = _version,
        };
        _emitLine(JsonSerializer.Serialize(hello) + "\n");
    }

    public HelperReadinessReport ReadReadiness()
    {
        DesktopSafetyState safety = _readDesktopSafety();
        bool interactive = _hasInteractiveWindowStation();
        bool driverPresent = !string.IsNullOrWhiteSpace(_driverPath) && File.Exists(_driverPath);

        if (!driverPresent)
        {
            return new HelperReadinessReport(
                Ready: false,
                Accessibility: interactive,
                ScreenRecording: interactive,
                InputMonitoring: interactive,
                ScreenLocked: safety.ScreenLocked,
                SecureDesktopActive: safety.SecureDesktopActive,
                StatusCode: "driver_missing",
                DiagnosticReason: "Bundled cua-driver.exe is missing.");
        }

        if (_driverPolicy is not null)
        {
            AuthenticodeVerificationResult sig = _driverPolicy.VerifySignedFile(_driverPath);
            if (!sig.Accepted)
            {
                return new HelperReadinessReport(
                    Ready: false,
                    Accessibility: interactive,
                    ScreenRecording: interactive,
                    InputMonitoring: interactive,
                    ScreenLocked: safety.ScreenLocked,
                    SecureDesktopActive: safety.SecureDesktopActive,
                    StatusCode: "driver_untrusted",
                    DiagnosticReason: $"Driver verification failed ({sig.Reason}).");
            }
        }

        if (safety.ScreenLocked)
        {
            return new HelperReadinessReport(
                Ready: false,
                Accessibility: interactive,
                ScreenRecording: interactive,
                InputMonitoring: interactive,
                ScreenLocked: true,
                SecureDesktopActive: safety.SecureDesktopActive,
                StatusCode: "screen_locked",
                DiagnosticReason: safety.Reason ?? "session_locked");
        }

        if (safety.SecureDesktopActive)
        {
            return new HelperReadinessReport(
                Ready: false,
                Accessibility: interactive,
                ScreenRecording: interactive,
                InputMonitoring: interactive,
                ScreenLocked: false,
                SecureDesktopActive: true,
                StatusCode: "secure_desktop",
                DiagnosticReason: safety.Reason ?? "secure_desktop");
        }

        if (!interactive)
        {
            return new HelperReadinessReport(
                Ready: false,
                Accessibility: false,
                ScreenRecording: false,
                InputMonitoring: false,
                ScreenLocked: false,
                SecureDesktopActive: false,
                StatusCode: "non_interactive_session",
                DiagnosticReason: "Helper is not attached to an interactive Windows desktop session.");
        }

        return new HelperReadinessReport(
            Ready: true,
            Accessibility: true,
            ScreenRecording: true,
            InputMonitoring: true,
            ScreenLocked: false,
            SecureDesktopActive: false,
            StatusCode: "ready",
            DiagnosticReason: null);
    }

    public void HandleRequestLine(string line)
    {
        if (string.IsNullOrWhiteSpace(line))
        {
            return;
        }

        JsonDocument doc;
        try
        {
            doc = JsonDocument.Parse(line);
        }
        catch (JsonException)
        {
            EmitError(null, "bad_request", "Expected a valid JSON object.");
            return;
        }

        using (doc)
        {
            JsonElement root = doc.RootElement;
            if (root.ValueKind != JsonValueKind.Object ||
                !root.TryGetProperty("id", out JsonElement idEl) || idEl.ValueKind != JsonValueKind.String ||
                !root.TryGetProperty("method", out JsonElement methodEl) || methodEl.ValueKind != JsonValueKind.String)
            {
                EmitError(null, "bad_request", "Expected {id, method, params}.");
                return;
            }

            string id = idEl.GetString()!;
            string method = methodEl.GetString()!;
            JsonElement paramsEl = root.TryGetProperty("params", out JsonElement p) && p.ValueKind == JsonValueKind.Object
                ? p
                : default;

            switch (method)
            {
                case "permissions":
                case "status":
                {
                    HelperReadinessReport report = ReadReadiness();
                    EmitResult(id, new
                    {
                        ready = report.Ready,
                        accessibility = report.Accessibility,
                        screenRecording = report.ScreenRecording,
                        inputMonitoring = report.InputMonitoring,
                        screenLocked = report.ScreenLocked,
                        secureDesktop = report.SecureDesktopActive,
                        statusCode = report.StatusCode,
                        diagnosticReason = report.DiagnosticReason,
                        pid = Environment.ProcessId,
                    });
                    break;
                }
                case "watch":
                {
                    if (paramsEl.ValueKind != JsonValueKind.Object ||
                        !paramsEl.TryGetProperty("watchId", out JsonElement watchIdEl) ||
                        watchIdEl.ValueKind != JsonValueKind.String ||
                        string.IsNullOrEmpty(watchIdEl.GetString()))
                    {
                        EmitError(id, "bad_request", "watch needs a non-empty watchId.");
                        return;
                    }

                    string watchId = watchIdEl.GetString()!;
                    lock (_watchLock)
                    {
                        _watchTimerCancellation?.Cancel();
                        _watchTimerCancellation?.Dispose();
                        _watchTimerCancellation = new CancellationTokenSource();
                        _watchId = watchId;
                        _watchGeneration++;
                        _lastSafetyState = null;
                        _watchActive.TrySetResult();
                    }

                    EmitResult(id, new { watchId });
                    PollSafetyWatch();
                    break;
                }
                case "unwatch":
                {
                    string? targetWatchId = paramsEl.ValueKind == JsonValueKind.Object &&
                        paramsEl.TryGetProperty("watchId", out JsonElement w) &&
                        w.ValueKind == JsonValueKind.String
                        ? w.GetString()
                        : null;
                    lock (_watchLock)
                    {
                        if (_watchId is not null && (targetWatchId is null || targetWatchId == _watchId))
                        {
                            _watchTimerCancellation?.Cancel();
                            _watchTimerCancellation?.Dispose();
                            _watchTimerCancellation = null;
                            _watchId = null;
                            _watchGeneration++;
                            _lastSafetyState = null;
                            _watchActive = new(TaskCreationOptions.RunContinuationsAsynchronously);
                        }
                    }

                    EmitResult(id, new { });
                    break;
                }
                default:
                    EmitError(id, "unknown_method", $"Unknown method {method}.");
                    break;
            }
        }
    }

    public void PollSafetyWatch()
    {
        string watchId;
        long generation;
        lock (_watchLock)
        {
            if (_watchId is null) return;
            watchId = _watchId;
            generation = _watchGeneration;
        }
        DesktopSafetyState current = _readDesktopSafety();
        string? payload = null;
        lock (_watchLock)
        {
            if (_watchId != watchId || _watchGeneration != generation) return;
            DesktopSafetyState? previous = _lastSafetyState;
            if (previous == current) return;
            _lastSafetyState = current;
            if (current.BlocksAutomation || (previous is not null && previous.BlocksAutomation))
                payload = SafetySignalSerializer.SerializeDesktopSafetyEvent(watchId, current);
        }
        if (payload is not null) _emitLine(payload);
    }

    public void Dispose()
    {
        lock (_watchLock)
        {
            _disposed = true;
            _watchTimerCancellation?.Cancel();
            _watchTimerCancellation?.Dispose();
            _watchTimerCancellation = null;
            _watchId = null;
            _watchGeneration++;
            _watchActive.TrySetCanceled();
        }
    }

    private void EmitResult(string id, object result)
    {
        _emitLine(JsonSerializer.Serialize(new { id, result }) + "\n");
    }

    private void EmitError(string? id, string code, string message)
    {
        if (id is null)
        {
            _emitLine(JsonSerializer.Serialize(new { type = "error", code, message }) + "\n");
        }
        else
        {
            _emitLine(JsonSerializer.Serialize(new { id, error = new { code, message } }) + "\n");
        }
    }
}
