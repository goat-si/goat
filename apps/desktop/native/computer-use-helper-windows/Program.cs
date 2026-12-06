using System.Text;

namespace Goat.ComputerUseHelper;

public static class Program
{
    public static readonly string[] McpHelloFeatures = ["sessions", "overlayAck"];

    public static string BuildMcpHelloGreeting(int pid) =>
        System.Text.Json.JsonSerializer.Serialize(new
        {
            type = "hello",
            protocol = DriverService.ProtocolVersion,
            pid,
            platform = "windows",
            features = McpHelloFeatures,
        });

    public static async Task<int> Main(string[] args)
    {
        bool mcpMode = args.Contains("--mcp", StringComparer.Ordinal);
        string driverPath = ResolveDriverPath(args);
        string version = typeof(Program).Assembly.GetName().Version?.ToString() ?? "0.1.0";
        int parentPid = ParseIntFlag(args, "--parent-pid") ?? 0;
        AuthenticodePolicy? driverPolicy = DriverVerificationConfig.ResolvePolicy(args);

        if (driverPolicy is null)
        {
#if DEBUG
            Console.Error.WriteLine(
                $"GOAT 2 Computer Use: WARNING driver verification disabled via dev opt-out ({DriverVerificationConfig.DevOptOutFlag} / {DriverVerificationConfig.DevOptOutEnvVar}).");
#else
            Console.Error.WriteLine("GOAT 2 Computer Use: refused to start without an active driver verification policy.");
            return 77;
#endif
        }

        if (mcpMode)
        {
            string? manifestPath = ParseStringFlag(args, "--capability-manifest");
            if (string.IsNullOrWhiteSpace(manifestPath) || !Path.IsPathRooted(manifestPath))
            {
                Console.Error.WriteLine("GOAT 2 Computer Use: --mcp requires --capability-manifest with an absolute path.");
                return 64;
            }

            if (string.IsNullOrWhiteSpace(driverPath) || !File.Exists(driverPath))
            {
                Console.Error.WriteLine("GOAT 2 Computer Use: bundled cua-driver.exe was not found.");
                return 79;
            }

            if (driverPolicy is not null)
            {
                AuthenticodeVerificationResult sig = driverPolicy.VerifySignedFile(driverPath);
                if (!sig.Accepted)
                {
                    Console.Error.WriteLine($"GOAT 2 Computer Use: refused untrusted cua-driver.exe ({sig.Reason}).");
                    return 77;
                }
            }
#if !DEBUG
            else
            {
                Console.Error.WriteLine("GOAT 2 Computer Use: refused to relay cua-driver.exe without driver verification.");
                return 77;
            }
#endif

            string greeting = BuildMcpHelloGreeting(Environment.ProcessId);
            Console.Error.WriteLine(greeting);

            var relay = new McpRelay();
            using var stdin = Console.OpenStandardInput();
            using var stdout = Console.OpenStandardOutput();
            try
            {
                return await relay.RunDriverRelayAsync(
                    driverPath,
                    manifestPath,
                    parentPid,
                    stdin,
                    stdout,
                    driverPolicy: driverPolicy).ConfigureAwait(false);
            }
            catch (UnauthorizedAccessException ex)
            {
                Console.Error.WriteLine($"GOAT 2 Computer Use: {ex.Message}");
                return 77;
            }
            catch (FileNotFoundException ex)
            {
                Console.Error.WriteLine($"GOAT 2 Computer Use: {ex.Message}");
                return 79;
            }
            catch (Exception ex)
            {
                Console.Error.WriteLine($"GOAT 2 Computer Use: {ex.Message}");
                return 78;
            }
        }

        var writeLock = new object();
        void Emit(string line)
        {
            lock (writeLock)
            {
                Console.Out.Write(line);
                Console.Out.Flush();
            }
        }

        using var service = new DriverService(version, driverPath, Emit, driverPolicy: driverPolicy);
        service.EmitHello();

        using var cts = new CancellationTokenSource();
        using var parentMonitor = new ParentLifetimeMonitor();
        parentMonitor.Start(parentPid, cts.Cancel);
        Task watchLoop = Task.Run(async () =>
        {
            try
            {
                while (true)
                {
                    await service.WaitForWatchActiveAsync(cts.Token).ConfigureAwait(false);
                    while (await service.WaitForWatchPollAsync(cts.Token).ConfigureAwait(false))
                    {
                        service.PollSafetyWatch();
                    }
                }
            }
            catch (OperationCanceledException)
            {
                // Normal exit.
            }
        });

        using var reader = new StreamReader(Console.OpenStandardInput(), Encoding.UTF8, detectEncodingFromByteOrderMarks: false);
        try
        {
            while (true)
            {
                string? line = await reader.ReadLineAsync(cts.Token).ConfigureAwait(false);
                if (line is null)
                {
                    break;
                }

                if (Encoding.UTF8.GetByteCount(line) > McpLineFramer.DefaultMaxLineBytes)
                {
                    Emit("{\"type\":\"error\",\"code\":\"line_too_long\",\"message\":\"Request line exceeds 1 MiB.\"}\n");
                    break;
                }

                service.HandleRequestLine(line);
            }
        }
        catch (OperationCanceledException) when (cts.IsCancellationRequested) { }
        finally
        {
            cts.Cancel();
            await watchLoop.ConfigureAwait(false);
        }
        return 0;
    }

    private static string ResolveDriverPath(string[] args)
    {
        string? explicitPath = ParseStringFlag(args, "--driver");
        if (!string.IsNullOrWhiteSpace(explicitPath))
        {
            return explicitPath;
        }

        return Path.Combine(AppContext.BaseDirectory, "cua-driver", "cua-driver.exe");
    }

    private static string? ParseStringFlag(string[] args, string flag)
    {
        for (int i = 0; i < args.Length - 1; i++)
        {
            if (string.Equals(args[i], flag, StringComparison.Ordinal))
            {
                return args[i + 1];
            }
        }

        return null;
    }

    private static int? ParseIntFlag(string[] args, string flag)
    {
        string? raw = ParseStringFlag(args, flag);
        return int.TryParse(raw, out int value) ? value : null;
    }
}
