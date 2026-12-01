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
}
