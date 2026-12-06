using System.Collections;
using System.Security.Cryptography.X509Certificates;
using System.Text;
using System.Text.Json;
using Xunit;

namespace Goat.ComputerUseHelper.Tests;

public sealed class HelperTests
{
    [Fact]
    public void McpLineFramer_SplitsChunkedFramesAndEnforcesLimit()
    {
        var framer = new McpLineFramer(maxLineBytes: 32);

        IReadOnlyList<byte[]> first = framer.Append(Encoding.UTF8.GetBytes("{\"id\":1}\n{\"id\":"));
        Assert.Single(first);
        Assert.Equal("{\"id\":1}", Encoding.UTF8.GetString(first[0]));

        IReadOnlyList<byte[]> second = framer.Append(Encoding.UTF8.GetBytes("2}\r\n"));
        Assert.Single(second);
        Assert.Equal("{\"id\":2}", Encoding.UTF8.GetString(second[0]));
        Assert.Equal(0, framer.BufferedBytes);

        Assert.Throws<McpFrameException>(() =>
            framer.Append(Encoding.UTF8.GetBytes("{\"payload\":\"" + new string('x', 40) + "\"}\n")));
        Assert.Equal(0, framer.BufferedBytes);
    }

    [Fact]
    public void McpLineFramer_RejectsNonObjectJsonAndInvalidUtf8()
    {
        var framer = new McpLineFramer();
        Assert.Throws<McpFrameException>(() => framer.Append(Encoding.UTF8.GetBytes("[1,2,3]\n")));
        Assert.Throws<McpFrameException>(() => framer.Append(new byte[] { 0xFF, 0xFE, (byte)'\n' }));
    }

    [Fact]
    public async Task McpRelay_PumpsBoundedJsonFramesBetweenStreams()
    {
        var relay = new McpRelay(maxLineBytes: 1024);
        using var input = new MemoryStream(Encoding.UTF8.GetBytes("{\"jsonrpc\":\"2.0\",\"id\":1}\n{\"jsonrpc\":\"2.0\",\"id\":2}\n"));
        using var output = new MemoryStream();
        var seen = new List<string>();

        await relay.PumpStreamAsync(input, output, acceptTail: false, frame =>
        {
            seen.Add(Encoding.UTF8.GetString(frame.Span));
        });

        Assert.Equal(2, seen.Count);
        Assert.Equal("{\"jsonrpc\":\"2.0\",\"id\":1}\n{\"jsonrpc\":\"2.0\",\"id\":2}\n", Encoding.UTF8.GetString(output.ToArray()));
    }

    [Fact]
    public void EscapeStopDetector_TriggersOnlyOnPhysicalEscapeDuringActiveSession()
    {
        Assert.True(EscapeStopDetector.ShouldStop(
            EscapeStopDetector.WmKeyDown,
            EscapeStopDetector.VkEscape,
            flags: 0,
            extraInfo: 0,
            sessionActive: true));

        Assert.False(EscapeStopDetector.ShouldStop(
            EscapeStopDetector.WmKeyDown,
            EscapeStopDetector.VkEscape,
            flags: DriverEventTag.InjectedFlag,
            extraInfo: unchecked((nuint)DriverEventTag.TagValue),
            sessionActive: true));

        Assert.False(EscapeStopDetector.ShouldStop(
            EscapeStopDetector.WmKeyDown,
            EscapeStopDetector.VkEscape,
            flags: 0,
            extraInfo: 0,
            sessionActive: false));

        Assert.False(EscapeStopDetector.ShouldStop(
            message: 0x0101, // WM_KEYUP
            EscapeStopDetector.VkEscape,
            flags: 0,
            extraInfo: 0,
            sessionActive: true));

        Assert.False(EscapeStopDetector.ShouldStop(
            EscapeStopDetector.WmKeyDown,
            virtualKeyCode: 0x41, // 'A'
            flags: 0,
            extraInfo: 0,
            sessionActive: true));
    }

    [Fact]
    public void HumanInputClassifier_IgnoresDriverTaggedEventsAndReportsHumanInput()
    {
        Assert.True(HumanInputClassifier.IsHumanPointerMessage(HumanInputClassifier.WmMouseMove, 0, 0));
        Assert.False(HumanInputClassifier.IsHumanPointerMessage(
            HumanInputClassifier.WmMouseMove,
            DriverEventTag.InjectedFlag,
            unchecked((nuint)DriverEventTag.TagValue)));
        Assert.True(HumanInputClassifier.IsHumanKeyboardMessage(EscapeStopDetector.WmKeyDown, 0, 0));
        Assert.False(HumanInputClassifier.IsHumanKeyboardMessage(
            EscapeStopDetector.WmKeyDown,
            DriverEventTag.InjectedFlag,
            unchecked((nuint)DriverEventTag.TagValue)));
    }

    [Fact]
    public void DesktopSafetyProbe_DetectsLockAndUacSecureDesktop()
    {
        DesktopSafetyState normal = DesktopSafetyProbe.Evaluate(true, "Default", false);
        Assert.False(normal.BlocksAutomation);

        DesktopSafetyState locked = DesktopSafetyProbe.Evaluate(true, "Default", true);
        Assert.True(locked.ScreenLocked);
        Assert.True(locked.BlocksAutomation);

        DesktopSafetyState uac = DesktopSafetyProbe.Evaluate(false, null, false);
        Assert.True(uac.SecureDesktopActive);
        Assert.True(uac.BlocksAutomation);

        DesktopSafetyState winlogon = DesktopSafetyProbe.Evaluate(true, "Winlogon", false);
        Assert.True(winlogon.ScreenLocked);
        Assert.True(winlogon.SecureDesktopActive);
    }

    [Fact]
    public void AuthenticodePolicy_AcceptsCertificateRenewalWithNewLeafThumbprint()
    {
        const string publisher = "CN=GOAT Labs, O=GOAT Labs, C=US";
        const string rootThumbprint = "AA11BB22CC33DD44EE55FF6677889900AABBCCDD";
        var policy = new AuthenticodePolicy([publisher], [rootThumbprint]);

        var originalCert = new AuthenticodeCertificateEvidence(
            SubjectDistinguishedName: "O=GOAT Labs, CN=GOAT Labs, C=US",
            LeafThumbprint: "1111111111111111111111111111111111111111",
            RootThumbprint: rootThumbprint,
            EnhancedKeyUsageOids: [AuthenticodePolicy.CodeSigningEkuOid],
            ChainTrusted: true,
            NotExpiredOrTimestamped: true,
            Revoked: false);

        var renewedCert = originalCert with
        {
            LeafThumbprint = "9999999999999999999999999999999999999999",
        };

        Assert.True(policy.Verify(originalCert).Accepted);
        Assert.True(policy.Verify(renewedCert).Accepted);
    }

    [Fact]
    public void AuthenticodePolicy_RejectsWrongPublisherUntrustedChainRevokedOrMissingEku()
    {
        const string publisher = "CN=GOAT Labs, O=GOAT Labs, C=US";
        const string rootThumbprint = "AA11BB22CC33DD44EE55FF6677889900AABBCCDD";
        var policy = new AuthenticodePolicy([publisher], [rootThumbprint]);

        var valid = new AuthenticodeCertificateEvidence(
            SubjectDistinguishedName: publisher,
            LeafThumbprint: "2222222222222222222222222222222222222222",
            RootThumbprint: rootThumbprint,
            EnhancedKeyUsageOids: [AuthenticodePolicy.CodeSigningEkuOid],
            ChainTrusted: true,
            NotExpiredOrTimestamped: true,
            Revoked: false);

        Assert.Equal("publisher_mismatch", policy.Verify(valid with { SubjectDistinguishedName = "CN=Other Corp, O=Other Corp, C=US" }).Reason);
        Assert.Equal("chain_untrusted", policy.Verify(valid with { ChainTrusted = false }).Reason);
        Assert.Equal("untrusted_root", policy.Verify(valid with { RootThumbprint = "0000000000000000000000000000000000000000" }).Reason);
        Assert.Equal("missing_code_signing_eku", policy.Verify(valid with { EnhancedKeyUsageOids = Array.Empty<string>() }).Reason);
        Assert.Equal("certificate_expired", policy.Verify(valid with { NotExpiredOrTimestamped = false }).Reason);
        Assert.Equal("certificate_revoked", policy.Verify(valid with { Revoked = true }).Reason);
        Assert.Equal("wintrust_unverified", policy.Verify(valid with { WinTrustVerified = false }).Reason);
    }

    [Fact]
    public void AuthenticodePolicy_RejectsTamperedBinaryEvenInDefaultShippingMode()
    {
        string tempDriver = Path.GetTempFileName();
        try
        {
            bool certExtractorCalled = false;
            AuthenticodePolicy? defaultPolicy = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: _ => null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustEBadDigest),
                extractEvidence: _ =>
                {
                    certExtractorCalled = true;
                    return new AuthenticodeCertificateEvidence(
                        SubjectDistinguishedName: "CN=GOAT Labs, O=GOAT Labs, C=US",
                        LeafThumbprint: "1111111111111111111111111111111111111111",
                        RootThumbprint: "AA11BB22CC33DD44EE55FF6677889900AABBCCDD",
                        EnhancedKeyUsageOids: [AuthenticodePolicy.CodeSigningEkuOid],
                        ChainTrusted: true,
                        NotExpiredOrTimestamped: true,
                        Revoked: false,
                        WinTrustVerified: true);
                });

            Assert.NotNull(defaultPolicy);
            Assert.True(defaultPolicy!.RequireSigned);

            AuthenticodeVerificationResult result = defaultPolicy.VerifySignedFile(tempDriver);
            Assert.False(result.Accepted);
            Assert.Equal("signature_tampered", result.Reason);
            Assert.False(certExtractorCalled);

            // Untrusted root, revoked cert, and untimestamped expired cert are also rejected in default mode.
            int[] failingStatuses =
            [
                WinTrustVerifier.CertEUntrustedRoot,
                WinTrustVerifier.CertERevoked,
                WinTrustVerifier.CertEExpired,
            ];
            foreach (int status in failingStatuses)
            {
                AuthenticodePolicy? policy = DriverVerificationConfig.ResolvePolicy(
                    Array.Empty<string>(),
                    getEnvironmentVariable: _ => null,
                    verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(status));
                Assert.NotNull(policy);
                Assert.False(policy!.VerifySignedFile(tempDriver).Accepted);
            }
        }
        finally
        {
            File.Delete(tempDriver);
        }
    }

    [Fact]
    public void AuthenticodePolicy_AcceptsTimestampedExpiredLeafAndRenewedCertWhenPublisherPolicyConfigured()
    {
        const string publisherA = "CN=GOAT Labs, O=GOAT Labs, C=US";
        const string publisherB = "CN=Example Release Signer, O=Example Org, C=US";
        const string rootThumbprint = "AA11BB22CC33DD44EE55FF6677889900AABBCCDD";
        string tempDriver = Path.GetTempFileName();
        try
        {
            // When WinVerifyTrust passes (standard Authenticode without WTD_LIFETIME_SIGNING_FLAG),
            // NotTimeValid on an expired leaf certificate is accepted because the signature carries
            // a valid trusted timestamp.
            var timestampedChain = AuthenticodePolicy.EvaluateChainForTimestampedTrust(
                [X509ChainStatusFlags.NotTimeValid],
                winTrustVerified: true);
            Assert.True(timestampedChain.ChainTrusted);
            Assert.True(timestampedChain.NotExpiredOrTimestamped);
            Assert.False(timestampedChain.Revoked);

            // Revoked or untrusted root errors are still rejected even when WinVerifyTrust is mocked true.
            var revokedChain = AuthenticodePolicy.EvaluateChainForTimestampedTrust(
                [X509ChainStatusFlags.NotTimeValid, X509ChainStatusFlags.Revoked],
                winTrustVerified: true);
            Assert.False(revokedChain.ChainTrusted);
            Assert.True(revokedChain.Revoked);

            var untrustedRootChain = AuthenticodePolicy.EvaluateChainForTimestampedTrust(
                [X509ChainStatusFlags.UntrustedRoot],
                winTrustVerified: true);
            Assert.False(untrustedRootChain.ChainTrusted);

            // End-to-end VerifySignedFile via GOAT2_CUA_WINDOWS_PUBLISHERS accepts timestamped
            // expired leaf + renewed leaf thumbprints from any configured publisher.
            string activeThumbprint = "AAAA1111AAAA1111AAAA1111AAAA1111AAAA1111";
            string activeSubject = publisherA;
            AuthenticodePolicy? policy = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: key => key == DriverVerificationConfig.PublishersEnvVar
                    ? $"{publisherA}; {publisherB}"
                    : null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(0),
                extractEvidence: _ => new AuthenticodeCertificateEvidence(
                    SubjectDistinguishedName: activeSubject,
                    LeafThumbprint: activeThumbprint,
                    RootThumbprint: rootThumbprint,
                    EnhancedKeyUsageOids: [AuthenticodePolicy.CodeSigningEkuOid],
                    ChainTrusted: timestampedChain.ChainTrusted,
                    NotExpiredOrTimestamped: timestampedChain.NotExpiredOrTimestamped,
                    Revoked: timestampedChain.Revoked,
                    WinTrustVerified: true));

            Assert.NotNull(policy);
            Assert.True(policy!.RequireSigned);

            AuthenticodeVerificationResult expiredButTimestamped = policy.VerifySignedFile(tempDriver);
            Assert.True(expiredButTimestamped.Accepted);
            Assert.Equal("ok", expiredButTimestamped.Reason);

            // Certificate renewal with brand-new leaf thumbprint on second configured publisher is accepted.
            activeThumbprint = "BBBB2222BBBB2222BBBB2222BBBB2222BBBB2222";
            activeSubject = publisherB;
            AuthenticodeVerificationResult renewed = policy.VerifySignedFile(tempDriver);
            Assert.True(renewed.Accepted);
            Assert.Equal("ok", renewed.Reason);

            // Unlisted publisher is rejected.
            activeSubject = "CN=Unlisted Signer, O=Other Corp, C=US";
            AuthenticodeVerificationResult wrongPublisher = policy.VerifySignedFile(tempDriver);
            Assert.False(wrongPublisher.Accepted);
            Assert.Equal("publisher_mismatch", wrongPublisher.Reason);

            // Untimestamped expired cert fails WinVerifyTrust with CERT_E_EXPIRED and is rejected.
            var expiredNoTimestampPolicy = new AuthenticodePolicy(
                allowedSubjects: [publisherA],
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.CertEExpired));
            AuthenticodeVerificationResult untimestamped = expiredNoTimestampPolicy.VerifySignedFile(tempDriver);
            Assert.False(untimestamped.Accepted);
            Assert.Equal("certificate_expired", untimestamped.Reason);
        }
        finally
        {
            File.Delete(tempDriver);
        }
    }

    [Fact]
    public void AuthenticodePolicy_HandlesUnsignedDriverAcrossDefaultSha256AndStrictSignedModes()
    {
        string tempDriver = Path.GetTempFileName();
        try
        {
            File.WriteAllText(tempDriver, "pinned-unsigned-driver-bytes");
            string actualSha256 = AuthenticodePolicy.ComputeFileSha256(tempDriver);

            // 1. Default shipping mode (no publishers, no SHA-256): unsigned / signature-stripped
            //    driver fails closed with RequireSigned=true ("unsigned_driver").
            AuthenticodePolicy? defaultPolicy = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: _ => null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustENoSignature));
            Assert.NotNull(defaultPolicy);
            Assert.True(defaultPolicy!.RequireSigned);
            AuthenticodeVerificationResult defaultUnsigned = defaultPolicy.VerifySignedFile(tempDriver);
            Assert.False(defaultUnsigned.Accepted);
            Assert.Equal("unsigned_driver", defaultUnsigned.Reason);

            // Even explicit requireSigned:false without a pinned SHA-256 digest fails closed.
            var unpinnedPolicy = new AuthenticodePolicy(
                requireSigned: false,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustENoSignature));
            AuthenticodeVerificationResult unpinnedUnsigned = unpinnedPolicy.VerifySignedFile(tempDriver);
            Assert.False(unpinnedUnsigned.Accepted);
            Assert.Equal("unsigned_driver", unpinnedUnsigned.Reason);

            // 2. Pinned SHA-256 behavior:
            //    - In Debug, matching SHA-256 accepts an unsigned dev binary ("unsigned_sha256_verified"),
            //      while mismatched/malformed SHA-256 fail closed.
            //    - In Release, GOAT2_CUA_DRIVER_SHA256 MUST NEVER disable RequireSigned: unsigned binaries
            //      still fail closed with "unsigned_driver", and SHA-256 acts strictly as an extra digest pin
            //      on top of a valid Authenticode signature.
            AuthenticodePolicy? matchingShaPolicy = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: key => key == DriverVerificationConfig.DriverSha256EnvVar
                    ? $"sha256:{actualSha256.ToLowerInvariant()}"
                    : null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustENoSignature));
            Assert.NotNull(matchingShaPolicy);
            AuthenticodeVerificationResult shaUnsignedResult = matchingShaPolicy!.VerifySignedFile(tempDriver);
#if DEBUG
            Assert.False(matchingShaPolicy.RequireSigned);
            Assert.True(shaUnsignedResult.Accepted);
            Assert.Equal("unsigned_sha256_verified", shaUnsignedResult.Reason);

            AuthenticodePolicy? mismatchedShaPolicy = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: key => key == DriverVerificationConfig.DriverSha256EnvVar
                    ? new string('0', 64)
                    : null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustENoSignature));
            Assert.NotNull(mismatchedShaPolicy);
            AuthenticodeVerificationResult shaMismatch = mismatchedShaPolicy!.VerifySignedFile(tempDriver);
            Assert.False(shaMismatch.Accepted);
            Assert.Equal("sha256_mismatch", shaMismatch.Reason);

            AuthenticodePolicy? malformedShaPolicy = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: key => key == DriverVerificationConfig.DriverSha256EnvVar
                    ? "not-a-valid-sha256"
                    : null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustENoSignature));
            Assert.NotNull(malformedShaPolicy);
            AuthenticodeVerificationResult shaInvalid = malformedShaPolicy!.VerifySignedFile(tempDriver);
            Assert.False(shaInvalid.Accepted);
            Assert.Equal("invalid_sha256_config", shaInvalid.Reason);
#else
            Assert.True(matchingShaPolicy.RequireSigned);
            Assert.False(shaUnsignedResult.Accepted);
            Assert.Equal("unsigned_driver", shaUnsignedResult.Reason);

            // Even explicit requireSigned:false with a matching SHA-256 fails closed on TrustENoSignature in Release.
            var releaseDirectShaPolicy = new AuthenticodePolicy(
                requireSigned: false,
                expectedSha256: actualSha256,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustENoSignature));
            AuthenticodeVerificationResult directUnsigned = releaseDirectShaPolicy.VerifySignedFile(tempDriver);
            Assert.False(directUnsigned.Accepted);
            Assert.Equal("unsigned_driver", directUnsigned.Reason);

            // On a validly Authenticode-signed binary in Release, GOAT2_CUA_DRIVER_SHA256 still pins the digest.
            AuthenticodeCertificateEvidence validEvidence = new(
                SubjectDistinguishedName: "CN=GOAT Labs, O=GOAT Labs, C=US",
                LeafThumbprint: "1111111111111111111111111111111111111111",
                RootThumbprint: "AA11BB22CC33DD44EE55FF6677889900AABBCCDD",
                EnhancedKeyUsageOids: [AuthenticodePolicy.CodeSigningEkuOid],
                ChainTrusted: true,
                NotExpiredOrTimestamped: true,
                Revoked: false,
                WinTrustVerified: true);

            AuthenticodePolicy? signedMatchingSha = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: key => key == DriverVerificationConfig.DriverSha256EnvVar
                    ? $"sha256:{actualSha256.ToLowerInvariant()}"
                    : null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(0),
                extractEvidence: _ => validEvidence);
            Assert.NotNull(signedMatchingSha);
            Assert.True(signedMatchingSha!.RequireSigned);
            Assert.True(signedMatchingSha.VerifySignedFile(tempDriver).Accepted);

            AuthenticodePolicy? signedMismatchSha = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: key => key == DriverVerificationConfig.DriverSha256EnvVar
                    ? new string('0', 64)
                    : null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(0),
                extractEvidence: _ => validEvidence);
            Assert.NotNull(signedMismatchSha);
            AuthenticodeVerificationResult signedMismatchResult = signedMismatchSha!.VerifySignedFile(tempDriver);
            Assert.False(signedMismatchResult.Accepted);
            Assert.Equal("sha256_mismatch", signedMismatchResult.Reason);

            AuthenticodePolicy? signedMalformedSha = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: key => key == DriverVerificationConfig.DriverSha256EnvVar
                    ? "not-a-valid-sha256"
                    : null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(0),
                extractEvidence: _ => validEvidence);
            Assert.NotNull(signedMalformedSha);
            AuthenticodeVerificationResult signedInvalidResult = signedMalformedSha!.VerifySignedFile(tempDriver);
            Assert.False(signedInvalidResult.Accepted);
            Assert.Equal("invalid_sha256_config", signedInvalidResult.Reason);
#endif

            // 3. Publisher policy configured via GOAT2_CUA_WINDOWS_PUBLISHERS: unsigned driver rejected.
            AuthenticodePolicy? publisherPolicy = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: key => key == DriverVerificationConfig.PublishersEnvVar
                    ? "CN=GOAT Labs, O=GOAT Labs, C=US"
                    : null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustENoSignature));
            Assert.NotNull(publisherPolicy);
            Assert.True(publisherPolicy!.RequireSigned);
            AuthenticodeVerificationResult unsignedWithPublishers = publisherPolicy.VerifySignedFile(tempDriver);
            Assert.False(unsignedWithPublishers.Accepted);
            Assert.Equal("unsigned_driver", unsignedWithPublishers.Reason);

            // 4. Explicit strict signed mode via flag or env var: unsigned driver rejected.
            AuthenticodePolicy? strictFlagPolicy = DriverVerificationConfig.ResolvePolicy(
                [DriverVerificationConfig.RequireSignedFlag],
                getEnvironmentVariable: _ => null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustENoSignature));
            Assert.NotNull(strictFlagPolicy);
            Assert.True(strictFlagPolicy!.RequireSigned);
            Assert.Equal("unsigned_driver", strictFlagPolicy.VerifySignedFile(tempDriver).Reason);

            AuthenticodePolicy? strictEnvPolicy = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: key => key == DriverVerificationConfig.RequireSignedEnvVar ? "true" : null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustENoSignature));
            Assert.NotNull(strictEnvPolicy);
            Assert.True(strictEnvPolicy!.RequireSigned);
            Assert.Equal("unsigned_driver", strictEnvPolicy.VerifySignedFile(tempDriver).Reason);
        }
        finally
        {
            File.Delete(tempDriver);
        }
    }

    [Fact]
    public void DriverVerificationConfig_EnablesStrictSignedPolicyByDefaultAndRestrictsDevOptOutToDebug()
    {
        AuthenticodePolicy? defaultPolicy = DriverVerificationConfig.ResolvePolicy(
            Array.Empty<string>(),
            getEnvironmentVariable: _ => null);
        Assert.NotNull(defaultPolicy);
        Assert.True(defaultPolicy!.RequireSigned);
        Assert.Empty(defaultPolicy.AllowedSubjects);

        AuthenticodePolicy? disabledEnvFalse = DriverVerificationConfig.ResolvePolicy(
            Array.Empty<string>(),
            getEnvironmentVariable: key => key == DriverVerificationConfig.DevOptOutEnvVar ? "0" : null);
        Assert.NotNull(disabledEnvFalse);
        Assert.True(disabledEnvFalse!.RequireSigned);

        AuthenticodePolicy? optedOutFlag = DriverVerificationConfig.ResolvePolicy(
            [DriverVerificationConfig.DevOptOutFlag],
            getEnvironmentVariable: _ => null,
            verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustENoSignature));

        AuthenticodePolicy? optedOutEnv = DriverVerificationConfig.ResolvePolicy(
            Array.Empty<string>(),
            getEnvironmentVariable: key => key == DriverVerificationConfig.DevOptOutEnvVar ? "1" : null,
            verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustENoSignature));

#if DEBUG
        Assert.True(DriverVerificationConfig.IsDevOptOutEnabled([DriverVerificationConfig.DevOptOutFlag], _ => null));
        Assert.True(DriverVerificationConfig.IsDevOptOutEnabled(
            Array.Empty<string>(),
            key => key == DriverVerificationConfig.DevOptOutEnvVar ? "1" : null));
        Assert.Null(optedOutFlag);
        Assert.Null(optedOutEnv);
#else
        Assert.False(DriverVerificationConfig.IsDevOptOutEnabled([DriverVerificationConfig.DevOptOutFlag], _ => null));
        Assert.False(DriverVerificationConfig.IsDevOptOutEnabled(
            Array.Empty<string>(),
            key => key == DriverVerificationConfig.DevOptOutEnvVar ? "1" : null));
        Assert.NotNull(optedOutFlag);
        Assert.True(optedOutFlag!.RequireSigned);
        Assert.NotNull(optedOutEnv);
        Assert.True(optedOutEnv!.RequireSigned);

        string tempDriver = Path.GetTempFileName();
        try
        {
            AuthenticodeVerificationResult flagResult = optedOutFlag.VerifySignedFile(tempDriver);
            Assert.False(flagResult.Accepted);
            Assert.Equal("unsigned_driver", flagResult.Reason);

            AuthenticodeVerificationResult envResult = optedOutEnv.VerifySignedFile(tempDriver);
            Assert.False(envResult.Accepted);
            Assert.Equal("unsigned_driver", envResult.Reason);
        }
        finally
        {
            File.Delete(tempDriver);
        }
#endif
    }

    [Fact]
    public void FilterDriverEnvironment_PreservesWindowsAllowlistAndStripsSecrets()
    {
        var rawEnv = new Hashtable
        {
            ["PATH"] = @"C:\Windows\System32;C:\Tools",
            ["SystemRoot"] = @"C:\Windows",
            ["WINDIR"] = @"C:\Windows",
            ["COMSPEC"] = @"C:\Windows\System32\cmd.exe",
            ["PATHEXT"] = ".COM;.EXE;.BAT;.CMD",
            ["TEMP"] = @"C:\Users\dev\AppData\Local\Temp",
            ["TMP"] = @"C:\Users\dev\AppData\Local\Temp",
            ["APPDATA"] = @"C:\Users\dev\AppData\Roaming",
            ["LOCALAPPDATA"] = @"C:\Users\dev\AppData\Local",
            ["PROGRAMDATA"] = @"C:\ProgramData",
            ["USERPROFILE"] = @"C:\Users\dev",
            ["USERNAME"] = "dev",
            ["HOMEDRIVE"] = "C:",
            ["HOMEPATH"] = @"\Users\dev",
            ["GOAT_AUTH_TOKEN"] = "secret-token-value",
            ["GOAT2_SESSION_SECRET"] = "secret-session-value",
            ["PROVIDER_API_KEY"] = "sk-test-secret",
            ["CLOUD_SECRET_ACCESS_KEY"] = "cloud-secret",
            ["VCS_TOKEN"] = "tok_secret",
            ["HTTP_PROXY"] = "http://user:pass@proxy.local:8080",
        };

        Dictionary<string, string> filtered = McpRelay.FilterDriverEnvironment(rawEnv);

        string[] expectedAllowed =
        [
            "PATH", "SYSTEMROOT", "WINDIR", "COMSPEC", "PATHEXT",
            "TEMP", "TMP", "APPDATA", "LOCALAPPDATA", "PROGRAMDATA",
            "USERPROFILE", "USERNAME", "HOMEDRIVE", "HOMEPATH",
        ];
        foreach (string key in expectedAllowed)
        {
            Assert.True(filtered.ContainsKey(key), $"Expected allowlisted variable {key} to be preserved.");
        }

        string[] expectedStripped =
        [
            "GOAT_AUTH_TOKEN", "GOAT2_SESSION_SECRET", "PROVIDER_API_KEY",
            "CLOUD_SECRET_ACCESS_KEY", "VCS_TOKEN", "HTTP_PROXY",
        ];
        foreach (string key in expectedStripped)
        {
            Assert.False(filtered.ContainsKey(key), $"Expected secret/non-allowlisted variable {key} to be stripped.");
        }

        Assert.Equal(expectedAllowed.Length, filtered.Count);
    }

    [Fact]
    public async Task McpRelay_RefusesUntrustedDriverBeforeSpawning()
    {
        string tempDriver = Path.GetTempFileName();
        try
        {
            var relay = new McpRelay();
            AuthenticodePolicy? defaultPolicyWithTamperedSig = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: _ => null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustEBadDigest));
            Assert.NotNull(defaultPolicyWithTamperedSig);

            using var input = new MemoryStream();
            using var output = new MemoryStream();
            await Assert.ThrowsAsync<UnauthorizedAccessException>(() =>
                relay.RunDriverRelayAsync(
                    driverPath: tempDriver,
                    capabilityManifestPath: Path.GetFullPath(tempDriver),
                    parentPid: 0,
                    hostInput: input,
                    hostOutput: output,
                    driverPolicy: defaultPolicyWithTamperedSig));

            // Unsigned / signature-stripped driver is also refused by default before spawning.
            AuthenticodePolicy? defaultPolicyWithUnsigned = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: _ => null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustENoSignature));
            Assert.NotNull(defaultPolicyWithUnsigned);
            await Assert.ThrowsAsync<UnauthorizedAccessException>(() =>
                relay.RunDriverRelayAsync(
                    driverPath: tempDriver,
                    capabilityManifestPath: Path.GetFullPath(tempDriver),
                    parentPid: 0,
                    hostInput: input,
                    hostOutput: output,
                    driverPolicy: defaultPolicyWithUnsigned));
        }
        finally
        {
            File.Delete(tempDriver);
        }
    }

    [Fact]
    public void DriverService_ReadReadinessBlocksUnsignedAndTamperedDriverInDefaultModeAndAllowsSignedDriver()
    {
        string tempDriver = Path.GetTempFileName();
        try
        {
            var safety = new DesktopSafetyState(ScreenLocked: false, SecureDesktopActive: false, Reason: null);

            AuthenticodePolicy? unsignedDefaultPolicy = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: _ => null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustENoSignature));
            var unsignedService = new DriverService(
                version: "0.69.0",
                driverPath: tempDriver,
                emitLine: _ => { },
                driverPolicy: unsignedDefaultPolicy,
                readDesktopSafety: () => safety,
                hasInteractiveWindowStation: () => true);

            HelperReadinessReport unsignedReport = unsignedService.ReadReadiness();
            Assert.False(unsignedReport.Ready);
            Assert.Equal("driver_untrusted", unsignedReport.StatusCode);
            Assert.NotNull(unsignedReport.DiagnosticReason);
            Assert.Contains("unsigned_driver", unsignedReport.DiagnosticReason);

            AuthenticodePolicy? signedDefaultPolicy = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: _ => null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(0),
                extractEvidence: _ => new AuthenticodeCertificateEvidence(
                    SubjectDistinguishedName: "CN=GOAT Labs, O=GOAT Labs, C=US",
                    LeafThumbprint: "1111111111111111111111111111111111111111",
                    RootThumbprint: "AA11BB22CC33DD44EE55FF6677889900AABBCCDD",
                    EnhancedKeyUsageOids: [AuthenticodePolicy.CodeSigningEkuOid],
                    ChainTrusted: true,
                    NotExpiredOrTimestamped: true,
                    Revoked: false,
                    WinTrustVerified: true));
            var readyService = new DriverService(
                version: "0.69.0",
                driverPath: tempDriver,
                emitLine: _ => { },
                driverPolicy: signedDefaultPolicy,
                readDesktopSafety: () => safety,
                hasInteractiveWindowStation: () => true);

            HelperReadinessReport signedReport = readyService.ReadReadiness();
            Assert.True(signedReport.Ready);
            Assert.Equal("ready", signedReport.StatusCode);

            AuthenticodePolicy? tamperedPolicy = DriverVerificationConfig.ResolvePolicy(
                Array.Empty<string>(),
                getEnvironmentVariable: _ => null,
                verifyWinTrust: _ => WinTrustVerifier.ClassifyWinTrustStatus(WinTrustVerifier.TrustEBadDigest));
            var blockedService = new DriverService(
                version: "0.69.0",
                driverPath: tempDriver,
                emitLine: _ => { },
                driverPolicy: tamperedPolicy,
                readDesktopSafety: () => safety,
                hasInteractiveWindowStation: () => true);

            HelperReadinessReport tamperedReport = blockedService.ReadReadiness();
            Assert.False(tamperedReport.Ready);
            Assert.Equal("driver_untrusted", tamperedReport.StatusCode);
            Assert.NotNull(tamperedReport.DiagnosticReason);
            Assert.Contains("signature_tampered", tamperedReport.DiagnosticReason);
        }
        finally
        {
            File.Delete(tempDriver);
        }
    }

    [Fact]
    public void DriverService_EmitsProtocolOneHelloAndStructuredReadiness()
    {
        var emitted = new List<string>();
        string tempDriver = Path.GetTempFileName();
        try
        {
            var safety = new DesktopSafetyState(ScreenLocked: false, SecureDesktopActive: false, Reason: null);
            var service = new DriverService(
                version: "0.69.0",
                driverPath: tempDriver,
                emitLine: emitted.Add,
                readDesktopSafety: () => safety,
                hasInteractiveWindowStation: () => true);

            service.EmitHello();
            Assert.Single(emitted);
            using (JsonDocument hello = JsonDocument.Parse(emitted[0]))
            {
                Assert.Equal("hello", hello.RootElement.GetProperty("type").GetString());
                Assert.Equal(1, hello.RootElement.GetProperty("protocol").GetInt32());
                Assert.Equal("windows", hello.RootElement.GetProperty("platform").GetString());
            }

            service.HandleRequestLine("{\"id\":\"req-1\",\"method\":\"permissions\",\"params\":{}}");
            Assert.Equal(2, emitted.Count);
            using (JsonDocument reply = JsonDocument.Parse(emitted[1]))
            {
                Assert.Equal("req-1", reply.RootElement.GetProperty("id").GetString());
                JsonElement result = reply.RootElement.GetProperty("result");
                Assert.True(result.GetProperty("ready").GetBoolean());
                Assert.Equal("ready", result.GetProperty("statusCode").GetString());
            }

            // Simulate lock transition while watched.
            service.HandleRequestLine("{\"id\":\"req-2\",\"method\":\"watch\",\"params\":{\"watchId\":\"w-1\"}}");
            safety = new DesktopSafetyState(ScreenLocked: true, SecureDesktopActive: false, Reason: "session_locked");
            service.PollSafetyWatch();

            string lastEvent = emitted[^1];
            using (JsonDocument evt = JsonDocument.Parse(lastEvent))
            {
                Assert.Equal("event", evt.RootElement.GetProperty("type").GetString());
                Assert.Equal("w-1", evt.RootElement.GetProperty("watchId").GetString());
                Assert.Equal("screenLocked", evt.RootElement.GetProperty("event").GetProperty("type").GetString());
                Assert.True(evt.RootElement.GetProperty("event").GetProperty("active").GetBoolean());
            }
        }
        finally
        {
            File.Delete(tempDriver);
        }
    }
    [Fact]
    public async Task SafetyWatch_ParksAndDoesNotProbeWhenUnwatched()
    {
        int reads = 0;
        var service = new DriverService("1", "unused", _ => { },
            readDesktopSafety: () => { Interlocked.Increment(ref reads); return new(false, false, null); });
        service.PollSafetyWatch();
        Assert.Equal(0, reads);
        using var cts = new CancellationTokenSource();
        Task waiting = service.WaitForWatchActiveAsync(cts.Token);
        Assert.False(waiting.IsCompleted);
        service.HandleRequestLine("{\"id\":\"1\",\"method\":\"watch\",\"params\":{\"watchId\":\"w\"}}");
        await waiting.WaitAsync(TimeSpan.FromSeconds(2));
        Assert.True(service.HasActiveWatch);
        service.HandleRequestLine("{\"id\":\"2\",\"method\":\"unwatch\",\"params\":{}}");
        Assert.False(service.HasActiveWatch);
        Task parked = service.WaitForWatchActiveAsync(cts.Token);
        Assert.False(parked.IsCompleted);
        cts.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => parked);
    }

    [Fact]
    public async Task SafetyWatch_DiscardsOldProbeAfterSameIdIsRewatched()
    {
        using var entered = new ManualResetEventSlim();
        using var release = new ManualResetEventSlim();
        int reads = 0;
        var emitted = new System.Collections.Concurrent.ConcurrentQueue<string>();
        var service = new DriverService("1", "unused", emitted.Enqueue, readDesktopSafety: () =>
        {
            int call = Interlocked.Increment(ref reads);
            if (call == 2) { entered.Set(); release.Wait(TimeSpan.FromSeconds(5)); }
            return call == 2 ? new(true, false, "old") : new(false, false, null);
        });
        const string watch = "{\"id\":\"1\",\"method\":\"watch\",\"params\":{\"watchId\":\"w\"}}";
        service.HandleRequestLine(watch);
        Task poll = Task.Run(service.PollSafetyWatch);
        Assert.True(entered.Wait(TimeSpan.FromSeconds(5)));
        try
        {
            service.HandleRequestLine("{\"id\":\"2\",\"method\":\"unwatch\",\"params\":{}}");
            service.HandleRequestLine(watch);
        }
        finally { release.Set(); }
        await poll.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.DoesNotContain(emitted, line => line.Contains("old"));
    }

    [Fact]
    public async Task MouseMoveCoalescer_CoalescesSubMillisecondBurstAndPreservesDistinctAttributionTimestamps()
    {
        var seen = new System.Collections.Concurrent.ConcurrentQueue<long>();
        var done = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        int count = 0;
        // 1 ms = 10_000 synthetic ticks; 1_000 sub-ms moves coalesce while distinct-ms gap timestamps stay intact.
        using var moves = new MouseMoveCoalescer(value =>
        {
            seen.Enqueue(value);
            if (Interlocked.Increment(ref count) == 4) done.TrySetResult();
        }, TimeSpan.FromMilliseconds(50), minDistinctTicks: 10_000);
        for (int i = 0; i < 1000; i++) moves.Move(i);
        moves.Move(4_990_000L);
        moves.Move(5_050_000L);
        moves.Move(5_110_000L);
        await done.Task.WaitAsync(TimeSpan.FromSeconds(5));
        long[] emitted = seen.ToArray();
        Assert.Contains(0L, emitted);
        Assert.Contains(4_990_000L, emitted);
        Assert.Contains(5_050_000L, emitted);
        Assert.Contains(5_110_000L, emitted);
        Assert.Equal(4, emitted.Length);
    }

    [Fact]
    public async Task MouseMoveCoalescer_FlushesBatchOnCapacityWithoutDroppingTimestamps()
    {
        var seen = new System.Collections.Concurrent.ConcurrentQueue<long>();
        var overflowFlushed = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        int count = 0;
        using var moves = new MouseMoveCoalescer(value =>
        {
            seen.Enqueue(value);
            if (Interlocked.Increment(ref count) == 5) overflowFlushed.TrySetResult();
        }, TimeSpan.FromMinutes(1), minDistinctTicks: 10_000, maxBuffered: 4);
        // Leading (0) emits immediately; next 4 fill buffer; 6th triggers an eager batch flush of those 4 without dropping any.
        for (int ms = 0; ms < 6; ms++) moves.Move(ms * 10_000L);
        await overflowFlushed.Task.WaitAsync(TimeSpan.FromSeconds(5));
        long[] emitted = seen.ToArray();
        for (int ms = 0; ms < 5; ms++) Assert.Contains(ms * 10_000L, emitted);
    }

    [Fact]
    public async Task ParentMonitor_DisposeIsSafeWithConcurrentParentExit()
    {
        for (int i = 0; i < 100; i++)
        {
            using var monitor = new ParentLifetimeMonitor();
            monitor.Start(int.MaxValue, () => { });
            await Task.WhenAll(Task.Run(monitor.Dispose), Task.Run(monitor.Dispose));
        }
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task Relay_OneSidedEofDrainsThenCleansUp(bool clientEof)
    {
        var blocked = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        int cleanups = 0;
        Task completed = Task.CompletedTask;
        Task drain = McpRelay.DrainPumpsAsync(
            clientEof ? completed : blocked.Task,
            clientEof ? blocked.Task : completed,
            () => { Interlocked.Increment(ref cleanups); blocked.TrySetResult(); },
            CancellationToken.None);
        // The other side is still open, so it must receive its drain opportunity.
        Assert.False(drain.IsCompleted);
        await drain.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.Equal(1, cleanups);
        Assert.True(blocked.Task.IsCompleted);
    }

    [Fact]
    public async Task Relay_BothPumpsCompleteWithoutKillingDriver()
    {
        int cleanups = 0;
        await McpRelay.DrainPumpsAsync(
            Task.CompletedTask,
            Task.CompletedTask,
            () => Interlocked.Increment(ref cleanups),
            CancellationToken.None).WaitAsync(TimeSpan.FromSeconds(5));
        Assert.Equal(0, cleanups);
    }

    [Fact]
    public async Task SafetyWatch_UnwatchWhileUnwatchedDoesNotStrandWaiter()
    {
        using var service = new DriverService("1", "unused", _ => { },
            readDesktopSafety: () => new(false, false, null));
        using var cts = new CancellationTokenSource();
        Task waiting = service.WaitForWatchActiveAsync(cts.Token);
        service.HandleRequestLine("{\"id\":\"1\",\"method\":\"unwatch\",\"params\":{}}");
        service.HandleRequestLine("{\"id\":\"2\",\"method\":\"watch\",\"params\":{\"watchId\":\"w\"}}");
        await waiting.WaitAsync(TimeSpan.FromSeconds(2));
        Assert.True(service.HasActiveWatch);
    }

    [Fact]
    public async Task Relay_JobAssignmentFailureCleansUpAndReportsError()
    {
        bool cleaned = false;
        InvalidOperationException error = await Assert.ThrowsAsync<InvalidOperationException>(() =>
            McpRelay.EnsureJobAssignmentAsync(() => false, () =>
            {
                cleaned = true;
                return Task.CompletedTask;
            }));
        Assert.True(cleaned);
        Assert.Contains("assign", error.Message);
    }

    [Fact]
    public async Task ParentMonitor_ParentExitCancelsServiceToken()
    {
        var parentExited = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var started = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var serviceCts = new CancellationTokenSource();
        using var monitor = new ParentLifetimeMonitor((_, token) =>
        {
            started.TrySetResult();
            return parentExited.Task.WaitAsync(token);
        });
        monitor.Start(123, serviceCts.Cancel);
        await started.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Task cancelled = Task.Delay(Timeout.InfiniteTimeSpan, serviceCts.Token);
        parentExited.SetResult();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(async () =>
            await cancelled.WaitAsync(TimeSpan.FromSeconds(5)));
        Assert.True(serviceCts.IsCancellationRequested);
    }

    [Fact]
    public async Task InputSignals_NonMoveEventsDoNotWaitForMoveWindow()
    {
        var events = new System.Collections.Concurrent.ConcurrentQueue<HumanInputSource>();
        var allInput = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var escaped = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        int count = 0;
        using var signals = new WindowsInputSignals((source, _) =>
        {
            events.Enqueue(source);
            if (Interlocked.Increment(ref count) == 4) allInput.TrySetResult();
        }, () => escaped.TrySetResult(), () => true, TimeSpan.FromMinutes(1));
        signals.DispatchMouse(HumanInputClassifier.WmMouseMove, 0, 0);
        signals.DispatchMouse(HumanInputClassifier.WmMouseMove, 0, 0);
        signals.DispatchMouse(HumanInputClassifier.WmLButtonDown, 0, 0);
        signals.DispatchMouse(HumanInputClassifier.WmMouseWheel, 0, 0);
        signals.DispatchKeyboard(EscapeStopDetector.WmKeyDown, 0x41, 0, 0);
        signals.DispatchKeyboard(EscapeStopDetector.WmKeyDown, EscapeStopDetector.VkEscape, 0, 0);
        await Task.WhenAll(allInput.Task, escaped.Task).WaitAsync(TimeSpan.FromSeconds(5));
        Assert.Equal(4, events.Count);
        Assert.Equal(3, events.Count(x => x == HumanInputSource.Pointer));
        Assert.Equal(1, events.Count(x => x == HumanInputSource.Keyboard));
    }

    [Fact]
    public void McpHelloGreeting_AdvertisesRequiredGoat2Features()
    {
        string greeting = Program.BuildMcpHelloGreeting(4242);
        using JsonDocument doc = JsonDocument.Parse(greeting);
        JsonElement root = doc.RootElement;
        Assert.Equal("hello", root.GetProperty("type").GetString());
        Assert.Equal(DriverService.ProtocolVersion, root.GetProperty("protocol").GetInt32());
        Assert.Equal(4242, root.GetProperty("pid").GetInt32());
        Assert.Equal("windows", root.GetProperty("platform").GetString());
        string[] features = root.GetProperty("features")
            .EnumerateArray()
            .Select(x => x.GetString() ?? string.Empty)
            .ToArray();
        Assert.Contains("sessions", features);
        Assert.Contains("overlayAck", features);
    }

}
