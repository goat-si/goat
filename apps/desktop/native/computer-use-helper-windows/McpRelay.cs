using System.Collections;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;

namespace Goat.ComputerUseHelper;

/// <summary>
/// Exception thrown when an incoming MCP JSON-RPC line exceeds the frame limit or contains
/// malformed UTF-8 / non-object JSON.
/// </summary>
public sealed class McpFrameException : Exception
{
    public McpFrameException(string message) : base(message) { }
}

/// <summary>
/// Bounded newline-delimited UTF-8 JSON object framer for stdio and named-pipe MCP streams.
/// Rejects lines exceeding <see cref="MaxLineBytes"/> (1 MiB) before allocating unbounded buffers.
/// </summary>
public sealed class McpLineFramer
{
    public const int DefaultMaxLineBytes = 1 << 20; // 1 MiB

    private static readonly UTF8Encoding StrictUtf8 = new(encoderShouldEmitUTF8Identifier: false, throwOnInvalidBytes: true);
    private readonly List<byte> _buffer = new();

    public int MaxLineBytes { get; }

    public int BufferedBytes => _buffer.Count;

    public McpLineFramer(int maxLineBytes = DefaultMaxLineBytes)
    {
        if (maxLineBytes <= 0)
        {
            throw new ArgumentOutOfRangeException(nameof(maxLineBytes), "Frame limit must be positive.");
        }

        MaxLineBytes = maxLineBytes;
    }

    /// <summary>
    /// Appends raw bytes and returns any complete validated JSON-RPC object frames (without trailing LF).
    /// </summary>
    public IReadOnlyList<byte[]> Append(ReadOnlySpan<byte> chunk)
    {
        var frames = new List<byte[]>();
        for (int i = 0; i < chunk.Length; i++)
        {
            byte value = chunk[i];
            if (value == (byte)'\n')
            {
                if (_buffer.Count > 0 && _buffer[^1] == (byte)'\r')
                {
                    _buffer.RemoveAt(_buffer.Count - 1);
                }

                if (_buffer.Count > 0)
                {
                    byte[] frame = _buffer.ToArray();
                    _buffer.Clear();
                    ValidateJsonObject(frame);
                    frames.Add(frame);
                }
                continue;
            }

            if (_buffer.Count >= MaxLineBytes)
            {
                _buffer.Clear();
                throw new McpFrameException($"MCP frame exceeded the {MaxLineBytes}-byte limit.");
            }

            _buffer.Add(value);
        }

        return frames;
    }

    /// <summary>
    /// Flushes a final unterminated frame on EOF when <paramref name="acceptTail"/> is true.
    /// </summary>
    public byte[]? FlushTail(bool acceptTail)
    {
        if (_buffer.Count == 0)
        {
            return null;
        }

        if (!acceptTail)
        {
            _buffer.Clear();
            throw new McpFrameException("Unterminated trailing bytes on MCP input stream.");
        }

        if (_buffer[^1] == (byte)'\r')
        {
            _buffer.RemoveAt(_buffer.Count - 1);
        }

        if (_buffer.Count == 0)
        {
            return null;
        }

        byte[] frame = _buffer.ToArray();
        _buffer.Clear();
        ValidateJsonObject(frame);
        return frame;
    }

    public static void ValidateJsonObject(ReadOnlySpan<byte> frame)
    {
        try
        {
            _ = StrictUtf8.GetString(frame);
        }
        catch (DecoderFallbackException ex)
        {
            throw new McpFrameException($"MCP frame is not valid UTF-8: {ex.Message}");
        }

        try
        {
            var reader = new Utf8JsonReader(frame, new JsonReaderOptions
            {
                AllowTrailingCommas = false,
                CommentHandling = JsonCommentHandling.Disallow,
                MaxDepth = 64,
            });
            if (!reader.Read() || reader.TokenType != JsonTokenType.StartObject)
            {
                throw new McpFrameException("MCP frame must be a single JSON object.");
            }

            reader.Skip();
            if (reader.Read())
            {
                throw new McpFrameException("MCP frame must not contain trailing tokens.");
            }
        }
        catch (JsonException ex)
        {
            throw new McpFrameException($"MCP frame is not valid JSON: {ex.Message}");
        }
    }
}

/// <summary>
/// Manages a Windows Job Object configured with <c>JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE</c> so every
/// descendant process (including <c>cua-driver.exe</c> and its helpers) terminates automatically
/// when the helper exits or crashes.
/// </summary>
public sealed class ProcessTreeJob : IDisposable
{
    private const int JobObjectExtendedLimitInformation = 9;
    private const uint JobObjectLimitKillOnJobClose = 0x00002000;

    private IntPtr _handle;
    private bool _disposed;

    public bool IsActive => _handle != IntPtr.Zero && !_disposed;

    public ProcessTreeJob()
    {
        if (!OperatingSystem.IsWindows())
        {
            return;
        }

        IntPtr job = CreateJobObjectW(IntPtr.Zero, null);
        if (job == IntPtr.Zero)
        {
            return;
        }

        var info = new JOBOBJECT_EXTENDED_LIMIT_INFORMATION
        {
            BasicLimitInformation = new JOBOBJECT_BASIC_LIMIT_INFORMATION
            {
                LimitFlags = JobObjectLimitKillOnJobClose,
            },
        };

        int size = Marshal.SizeOf<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>();
        IntPtr ptr = Marshal.AllocHGlobal(size);
        try
        {
            Marshal.StructureToPtr(info, ptr, false);
            if (!SetInformationJobObject(job, JobObjectExtendedLimitInformation, ptr, (uint)size))
            {
                CloseHandle(job);
                return;
            }
        }
        finally
        {
            Marshal.FreeHGlobal(ptr);
        }

        _handle = job;
    }

    public bool Assign(Process process)
    {
        if (!IsActive || !OperatingSystem.IsWindows())
        {
            return false;
        }

        return AssignProcessToJobObject(_handle, process.Handle);
    }

    public void TerminateTree(uint exitCode = 1)
    {
        if (!IsActive || !OperatingSystem.IsWindows())
        {
            return;
        }

        _ = TerminateJobObject(_handle, exitCode);
    }

    public void Dispose()
    {
        if (_disposed)
        {
            return;
        }

        _disposed = true;
        if (_handle != IntPtr.Zero && OperatingSystem.IsWindows())
        {
            CloseHandle(_handle);
            _handle = IntPtr.Zero;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct JOBOBJECT_BASIC_LIMIT_INFORMATION
    {
        public long PerProcessUserTimeLimit;
        public long PerJobUserTimeLimit;
        public uint LimitFlags;
        public UIntPtr MinimumWorkingSetSize;
        public UIntPtr MaximumWorkingSetSize;
        public uint ActiveProcessLimit;
        public UIntPtr Affinity;
        public uint PriorityClass;
        public uint SchedulingClass;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct IO_COUNTERS
    {
        public ulong ReadOperationCount;
        public ulong WriteOperationCount;
        public ulong OtherOperationCount;
        public ulong ReadTransferCount;
        public ulong WriteTransferCount;
        public ulong OtherTransferCount;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct JOBOBJECT_EXTENDED_LIMIT_INFORMATION
    {
        public JOBOBJECT_BASIC_LIMIT_INFORMATION BasicLimitInformation;
        public IO_COUNTERS IoInfo;
        public UIntPtr ProcessMemoryLimit;
        public UIntPtr JobMemoryLimit;
        public UIntPtr PeakProcessMemoryUsed;
        public UIntPtr PeakJobMemoryUsed;
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr CreateJobObjectW(IntPtr lpJobAttributes, string? lpName);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool SetInformationJobObject(
        IntPtr hJob,
        int infoType,
        IntPtr lpJobObjectInfo,
        uint cbJobObjectInfoLength);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool AssignProcessToJobObject(IntPtr hJob, IntPtr hProcess);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool TerminateJobObject(IntPtr hJob, uint uExitCode);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool CloseHandle(IntPtr hObject);
}

/// <summary>
/// Monitors a parent host PID and fires <paramref name="onParentExited"/> immediately if the host
/// dies or is already gone.
/// </summary>
public sealed class ParentLifetimeMonitor : IDisposable
{
    private readonly CancellationTokenSource _cts = new();
    private readonly object _gate = new();
    private bool _disposed;
    private readonly Func<int, CancellationToken, Task> _waitForParent;

    public ParentLifetimeMonitor(Func<int, CancellationToken, Task>? waitForParent = null)
    {
        _waitForParent = waitForParent ?? WaitForParentAsync;
    }

    private static async Task WaitForParentAsync(int parentPid, CancellationToken token)
    {
        using var parent = Process.GetProcessById(parentPid);
        await parent.WaitForExitAsync(token).ConfigureAwait(false);
    }

    public void Start(int parentPid, Action onParentExited)
    {
        if (parentPid <= 0) return;
        lock (_gate)
        {
            ObjectDisposedException.ThrowIf(_disposed, this);
            CancellationToken token = _cts.Token;
            _ = Task.Run(async () =>
            {
                try
                {
                    await _waitForParent(parentPid, token).ConfigureAwait(false);
                }
                catch (OperationCanceledException) { return; }
                catch (ArgumentException) { }
                catch (InvalidOperationException) { }
                lock (_gate)
                {
                    if (!_disposed && !token.IsCancellationRequested) onParentExited();
                }
            });
        }
    }

    public void Dispose()
    {
        lock (_gate)
        {
            if (_disposed) return;
            _disposed = true;
            _cts.Cancel();
            _cts.Dispose();
        }
    }

}

/// <summary>
/// Bidirectional bounded JSON-RPC MCP relay between the host stdio/pipe transport and a child
/// <c>cua-driver.exe</c> process. Guarantees clean process-tree teardown on EOF, framing violation,
/// parent death, or cancellation.
/// </summary>
public sealed class McpRelay
{
    private static readonly byte[] Newline = [(byte)'\n'];
    private readonly int _maxLineBytes;

    public McpRelay(int maxLineBytes = McpLineFramer.DefaultMaxLineBytes)
    {
        _maxLineBytes = maxLineBytes;
    }

    /// <summary>
    /// Pumps bounded newline-delimited JSON objects from <paramref name="source"/> to
    /// <paramref name="destination"/>, optionally inspecting each frame via <paramref name="onFrame"/>.
    /// </summary>
    public async Task PumpStreamAsync(
        Stream source,
        Stream destination,
        bool acceptTail,
        Action<ReadOnlyMemory<byte>>? onFrame = null,
        CancellationToken cancellationToken = default)
    {
        var framer = new McpLineFramer(_maxLineBytes);
        byte[] chunk = new byte[16 * 1024];

        while (true)
        {
            int read = await source.ReadAsync(chunk.AsMemory(0, chunk.Length), cancellationToken).ConfigureAwait(false);
            if (read <= 0)
            {
                break;
            }

            IReadOnlyList<byte[]> frames = framer.Append(chunk.AsSpan(0, read));
            foreach (byte[] frame in frames)
            {
                onFrame?.Invoke(frame);
                await destination.WriteAsync(frame, cancellationToken).ConfigureAwait(false);
                await destination.WriteAsync(Newline, cancellationToken).ConfigureAwait(false);
                await destination.FlushAsync(cancellationToken).ConfigureAwait(false);
            }
        }

        byte[]? tail = framer.FlushTail(acceptTail);
        if (tail is not null)
        {
            onFrame?.Invoke(tail);
            await destination.WriteAsync(tail, cancellationToken).ConfigureAwait(false);
            await destination.WriteAsync(Newline, cancellationToken).ConfigureAwait(false);
            await destination.FlushAsync(cancellationToken).ConfigureAwait(false);
        }
    }

    // These lifecycle operations are shared with tests so failures need no real driver process.
    public static async Task EnsureJobAssignmentAsync(Func<bool> assign, Func<Task> cleanup)
    {
        if (assign()) return;
        await cleanup().ConfigureAwait(false);
        throw new InvalidOperationException("Failed to assign cua-driver.exe to the process job.");
    }

    public static async Task DrainPumpsAsync(Task toDriver, Task fromDriver, Action killDriver,
        CancellationToken cancellationToken)
    {
        _ = toDriver.ContinueWith(t => { _ = t.Exception; }, TaskContinuationOptions.OnlyOnFaulted);
        _ = fromDriver.ContinueWith(t => { _ = t.Exception; }, TaskContinuationOptions.OnlyOnFaulted);
        Task cancelled = Task.Delay(Timeout.InfiniteTimeSpan, cancellationToken);
        Task first = await Task.WhenAny(toDriver, fromDriver, cancelled).ConfigureAwait(false);
        if (first == cancelled) throw new OperationCanceledException(cancellationToken);
        Task other = first == toDriver ? fromDriver : toDriver;
        await Task.WhenAny(other, Task.Delay(TimeSpan.FromSeconds(1)), cancelled).ConfigureAwait(false);
        if (cancellationToken.IsCancellationRequested) throw new OperationCanceledException(cancellationToken);
        // Bounded 1s drain grace prevents asymmetric EOF hangs (e.g. driver stdout EOF while
        // host stdin stays open, or wedged driver after host stdin closes); when both pumps
        // finish cleanly within the grace, let the driver exit naturally without killing it.
        bool otherCompleted = other.IsCompleted;
        if (!otherCompleted) killDriver();
        await first.ConfigureAwait(false);
        if (otherCompleted) await other.ConfigureAwait(false);
    }

    /// <summary>
    /// Filters an inherited process environment down to the strict Windows allowlist so no host
    /// credentials, API keys, or session tokens leak into child <c>cua-driver.exe</c> processes.
    /// </summary>
    public static Dictionary<string, string> FilterDriverEnvironment(IDictionary inheritedEnvironment) =>
        DriverEnvironmentPolicy.FilterDriverEnvironment(inheritedEnvironment);

    /// <summary>
    /// Runs <c>cua-driver.exe</c> in direct embedded MCP mode under a Windows Job Object and relays
    /// bounded JSON-RPC frames over stdio until either side closes, the parent dies, or cancellation
    /// is requested.
    /// </summary>
    public async Task<int> RunDriverRelayAsync(
        string driverPath,
        string capabilityManifestPath,
        int parentPid,
        Stream hostInput,
        Stream hostOutput,
        IReadOnlyDictionary<string, string>? extraEnvironment = null,
        AuthenticodePolicy? driverPolicy = null,
        CancellationToken cancellationToken = default)
    {
        if (string.IsNullOrWhiteSpace(driverPath) || !File.Exists(driverPath))
        {
            throw new FileNotFoundException("Bundled cua-driver.exe was not found.", driverPath);
        }

        if (driverPolicy is not null)
        {
            AuthenticodeVerificationResult sig = driverPolicy.VerifySignedFile(driverPath);
            if (!sig.Accepted)
            {
                throw new UnauthorizedAccessException($"Driver Authenticode verification failed ({sig.Reason}).");
            }
        }

        if (string.IsNullOrWhiteSpace(capabilityManifestPath) || !Path.IsPathRooted(capabilityManifestPath))
        {
            throw new ArgumentException("Capability manifest path must be absolute.", nameof(capabilityManifestPath));
        }

        using var job = new ProcessTreeJob();
        using var relayCts = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        using var parentMonitor = new ParentLifetimeMonitor();

        var startInfo = new ProcessStartInfo
        {
            FileName = driverPath,
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            RedirectStandardError = false,
        };
        startInfo.ArgumentList.Add("mcp");
        startInfo.ArgumentList.Add("--direct");
        startInfo.ArgumentList.Add("--embedded");

        // Clear all inherited process variables and copy only the strict Windows allowlist so
        // host credentials/tokens never leak to cua-driver.exe.
        Dictionary<string, string> filteredEnvironment = FilterDriverEnvironment(Environment.GetEnvironmentVariables());
        startInfo.Environment.Clear();
        foreach (var pair in filteredEnvironment)
        {
            startInfo.Environment[pair.Key] = pair.Value;
        }

        if (extraEnvironment is not null)
        {
            foreach (var pair in extraEnvironment)
            {
                if (DriverEnvironmentPolicy.IsHostSettable(pair.Key))
                {
                    startInfo.Environment[pair.Key] = pair.Value;
                }
            }
        }

        // Mandatory embedded + privacy flags are set last so nothing in extraEnvironment can override them.
        startInfo.Environment["CUA_DRIVER_EMBEDDED"] = "1";
        startInfo.Environment["CUA_DRIVER_EMBEDDED_HOST_PID"] = Environment.ProcessId.ToString();
        startInfo.Environment["CUA_DRIVER_CAPABILITY_MANIFEST_FILE"] = capabilityManifestPath;
        startInfo.Environment["CUA_DRIVER_CAPABILITY_MANIFEST_APPROVED"] = "1";
        startInfo.Environment["CUA_DRIVER_PERMISSION_MODE"] = "standard";
        startInfo.Environment["CUA_DRIVER_RS_TELEMETRY_ENABLED"] = "false";
        startInfo.Environment["CUA_TELEMETRY_ENABLED"] = "false";
        startInfo.Environment["CUA_DRIVER_RS_UPDATE_CHECK"] = "false";

        using var driver = Process.Start(startInfo)
            ?? throw new InvalidOperationException("Failed to start cua-driver.exe.");

        await EnsureJobAssignmentAsync(
            () => job.Assign(driver),
            async () =>
            {
                try { driver.Kill(entireProcessTree: true); }
                catch (InvalidOperationException) { }
                await driver.WaitForExitAsync().ConfigureAwait(false);
            }).ConfigureAwait(false);

        void KillDriverTree()
        {
            try
            {
                relayCts.Cancel();
            }
            catch (ObjectDisposedException)
            {
                // Already disposed during shutdown.
            }

            try
            {
                if (!driver.HasExited)
                {
                    driver.Kill(entireProcessTree: true);
                }
            }
            catch (Exception)
            {
                // Fall back to job object termination below.
            }

            job.TerminateTree(137);
        }

        parentMonitor.Start(parentPid, KillDriverTree);

        Task toDriver = Task.Run(async () =>
        {
            try
            {
                await PumpStreamAsync(
                    hostInput,
                    driver.StandardInput.BaseStream,
                    acceptTail: false,
                    cancellationToken: relayCts.Token).ConfigureAwait(false);
            }
            finally
            {
                try
                {
                    driver.StandardInput.Close();
                }
                catch (Exception)
                {
                    // Stream already closed.
                }
            }
        }, CancellationToken.None);

        Task fromDriver = Task.Run(async () =>
        {
            await PumpStreamAsync(
                driver.StandardOutput.BaseStream,
                hostOutput,
                acceptTail: true,
                cancellationToken: relayCts.Token).ConfigureAwait(false);
        }, CancellationToken.None);

        try
        {
            await DrainPumpsAsync(toDriver, fromDriver, KillDriverTree, relayCts.Token).ConfigureAwait(false);
        }
        catch (McpFrameException)
        {
            KillDriverTree();
            return 65;
        }
        catch (OperationCanceledException)
        {
            KillDriverTree();
            return 137;
        }
        catch (IOException)
        {
            KillDriverTree();
            return 74;
        }
        finally
        {
            if (!driver.HasExited)
            {
                using var exitCts = new CancellationTokenSource(TimeSpan.FromSeconds(1));
                try
                {
                    await driver.WaitForExitAsync(exitCts.Token).ConfigureAwait(false);
                }
                catch (OperationCanceledException)
                {
                    // Driver did not exit naturally within the grace window; terminate tree below.
                }
            }

            if (!driver.HasExited)
            {
                KillDriverTree();
            }

            await driver.WaitForExitAsync(CancellationToken.None).ConfigureAwait(false);
        }

        return driver.ExitCode;
    }
}

public static class DriverEnvironmentPolicy
{
    /// <summary>
    /// Strict Windows environment allowlist inherited by child <c>cua-driver.exe</c> processes,
    /// mirroring macOS <c>DriverEnvironment.swift</c> so no GOAT credentials or tokens ever leak.
    /// </summary>
    public static readonly IReadOnlySet<string> InheritedAllowlist = new HashSet<string>(StringComparer.OrdinalIgnoreCase)
    {
        "PATH",
        "SYSTEMROOT",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "TEMP",
        "TMP",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "USERPROFILE",
        "USERNAME",
        "HOMEDRIVE",
        "HOMEPATH",
    };

    private static readonly HashSet<string> HostSettable = new(StringComparer.Ordinal)
    {
        "CUA_DRIVER_WINDOW_CHANGE_TIMEOUT_MS",
        "CUA_DRIVER_WINDOW_CHANGE_POLL_MS",
        "CUA_DRIVER_KEY_GAP_MS",
        "CUA_LOG",
    };

    public static bool IsInheritedAllowed(string name) =>
        !string.IsNullOrEmpty(name) && InheritedAllowlist.Contains(name);

    public static bool IsHostSettable(string name) => HostSettable.Contains(name);

    public static Dictionary<string, string> FilterDriverEnvironment(IDictionary inheritedEnvironment)
    {
        var filtered = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        if (inheritedEnvironment is null)
        {
            return filtered;
        }

        foreach (DictionaryEntry entry in inheritedEnvironment)
        {
            if (entry.Key is string key &&
                entry.Value is string value &&
                IsInheritedAllowed(key))
            {
                filtered[key] = value;
            }
        }

        return filtered;
    }
}
