using System.Security.Cryptography.X509Certificates;
using System.Text.Json;

namespace Goat.ComputerUseHelper;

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
    bool Revoked);

public sealed record AuthenticodeVerificationResult(
    bool Accepted,
    string Reason,
    string? MatchedPublisher = null);

/// <summary>
/// Authenticode signature verification policy supporting seamless certificate renewal.
/// Validates publisher identity (exact subject O/CN), Code Signing EKU (<c>1.3.6.1.5.5.7.3.3</c>),
/// chain trust to an allowed root/OS trust store, and revocation/validity status instead of pinning
/// a single expiring leaf certificate thumbprint.
/// </summary>
public sealed class AuthenticodePolicy
{
    public const string CodeSigningEkuOid = "1.3.6.1.5.5.7.3.3";

    private readonly HashSet<string> _allowedSubjects;
    private readonly HashSet<string> _allowedRootThumbprints;

    public AuthenticodePolicy(
        IEnumerable<string> allowedSubjects,
        IEnumerable<string>? allowedRootThumbprints = null)
    {
        _allowedSubjects = new HashSet<string>(
            allowedSubjects.Select(NormalizeDistinguishedName).Where(s => s.Length > 0),
            StringComparer.OrdinalIgnoreCase);

        _allowedRootThumbprints = new HashSet<string>(
            (allowedRootThumbprints ?? Array.Empty<string>())
                .Select(NormalizeThumbprint)
                .Where(t => t.Length > 0),
            StringComparer.OrdinalIgnoreCase);
    }

    /// <summary>
    /// Verifies Authenticode evidence across certificate renewals: a renewed leaf certificate with
    /// a brand-new thumbprint is accepted as long as its publisher identity, Code Signing EKU, and
    /// trusted certificate chain remain valid.
    /// </summary>
    public AuthenticodeVerificationResult Verify(AuthenticodeCertificateEvidence? evidence)
    {
        if (evidence is null)
        {
            return new AuthenticodeVerificationResult(false, "signature_missing");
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
        if (normalizedSubject.Length == 0 || !_allowedSubjects.Contains(normalizedSubject))
        {
            return new AuthenticodeVerificationResult(false, "publisher_mismatch");
        }

        return new AuthenticodeVerificationResult(true, "ok", normalizedSubject);
    }

    /// <summary>
    /// Extracts <see cref="AuthenticodeCertificateEvidence"/> from a signed executable's
    /// X.509 certificate and verifies it against this policy.
    /// </summary>
    public AuthenticodeVerificationResult VerifySignedFile(string filePath)
    {
        if (string.IsNullOrWhiteSpace(filePath) || !File.Exists(filePath))
        {
            return new AuthenticodeVerificationResult(false, "file_missing");
        }

        try
        {
            #pragma warning disable SYSLIB0057
            using var rawCert = X509Certificate.CreateFromSignedFile(filePath);
            #pragma warning restore SYSLIB0057
            using var cert = new X509Certificate2(rawCert);
            using var chain = new X509Chain();
            chain.ChainPolicy.RevocationMode = X509RevocationMode.Online;
            chain.ChainPolicy.RevocationFlag = X509RevocationFlag.ExcludeRoot;
            chain.ChainPolicy.VerificationFlags = X509VerificationFlags.NoFlag;
            chain.ChainPolicy.ApplicationPolicy.Add(new System.Security.Cryptography.Oid(CodeSigningEkuOid));

            bool chainValid = chain.Build(cert);
            bool revoked = chain.ChainStatus.Any(s =>
                s.Status.HasFlag(X509ChainStatusFlags.Revoked));
            bool expired = chain.ChainStatus.Any(s =>
                s.Status.HasFlag(X509ChainStatusFlags.NotTimeValid));

            string rootThumbprint = chain.ChainElements.Count > 0
                ? chain.ChainElements[^1].Certificate.Thumbprint
                : string.Empty;

            var ekus = new List<string>();
            foreach (X509Extension extension in cert.Extensions)
            {
                if (extension is X509EnhancedKeyUsageExtension ekuExt)
                {
                    foreach (System.Security.Cryptography.Oid oid in ekuExt.EnhancedKeyUsages)
                    {
                        if (!string.IsNullOrEmpty(oid.Value))
                        {
                            ekus.Add(oid.Value);
                        }
                    }
                }
            }

            var evidence = new AuthenticodeCertificateEvidence(
                SubjectDistinguishedName: cert.Subject,
                LeafThumbprint: cert.Thumbprint,
                RootThumbprint: rootThumbprint,
                EnhancedKeyUsageOids: ekus,
                ChainTrusted: chainValid,
                NotExpiredOrTimestamped: !expired,
                Revoked: revoked);

            return Verify(evidence);
        }
        catch (Exception)
        {
            return new AuthenticodeVerificationResult(false, "signature_unreadable");
        }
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
public sealed class DriverService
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
                    DiagnosticReason: $"Driver Authenticode verification failed ({sig.Reason}).");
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
                        _watchId = watchId;
                        _lastSafetyState = null;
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
                        if (targetWatchId is null || targetWatchId == _watchId)
                        {
                            _watchId = null;
                            _lastSafetyState = null;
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
        string? watchId;
        DesktopSafetyState? previous;
        DesktopSafetyState current = _readDesktopSafety();

        lock (_watchLock)
        {
            watchId = _watchId;
            if (watchId is null)
            {
                return;
            }

            previous = _lastSafetyState;
            if (previous == current)
            {
                return;
            }

            _lastSafetyState = current;
        }

        if (current.BlocksAutomation || (previous is not null && previous.BlocksAutomation))
        {
            _emitLine(SafetySignalSerializer.SerializeDesktopSafetyEvent(watchId, current));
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
