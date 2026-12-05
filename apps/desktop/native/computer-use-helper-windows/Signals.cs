using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text.Json;

namespace Goat.ComputerUseHelper;

/// <summary>
/// Identifies events posted by the GOAT driver so human-input and physical-Esc hooks never
/// misclassify agent automation as human interaction.
/// </summary>
public static class DriverEventTag
{
    /// <summary>
    /// ASCII "GOATCUA1" in big-endian 64-bit form, shared across native helpers.
    /// </summary>
    public const ulong TagValue = 0x474F_4154_4355_4131UL;
    public const uint TagLow32 = 0x4355_4131U;

    /// <summary>
    /// LLKHF_INJECTED / LLMHF_INJECTED flag bit set by Windows SendInput.
    /// </summary>
    public const uint InjectedFlag = 0x0000_0010U;

    public static bool IsDriverOwned(nuint extraInfo, uint flags)
    {
        ulong value = extraInfo;
        if (value == TagValue)
        {
            return true;
        }

        // On 32-bit pointer sizes only the lower 32 bits fit in dwExtraInfo.
        if (nuint.Size == 4 && value == TagLow32 && (flags & InjectedFlag) != 0)
        {
            return true;
        }

        return false;
    }
}

/// <summary>
/// Pure physical Escape emergency-stop detector for Windows low-level keyboard hooks.
/// </summary>
public static class EscapeStopDetector
{
    public const uint VkEscape = 0x1B;
    public const uint WmKeyDown = 0x0100;
    public const uint WmSysKeyDown = 0x0104;

    public static bool ShouldStop(
        uint message,
        uint virtualKeyCode,
        uint flags,
        nuint extraInfo,
        bool sessionActive)
    {
        if (!sessionActive)
        {
            return false;
        }

        if (message != WmKeyDown && message != WmSysKeyDown)
        {
            return false;
        }

        if (virtualKeyCode != VkEscape)
        {
            return false;
        }

        return !DriverEventTag.IsDriverOwned(extraInfo, flags);
    }
}

public enum HumanInputSource
{
    Pointer,
    Keyboard,
}

/// <summary>
/// Pure human-input classifier for Windows low-level mouse and keyboard hooks.
/// </summary>
public static class HumanInputClassifier
{
    public const uint WmMouseMove = 0x0200;
    public const uint WmLButtonDown = 0x0201;
    public const uint WmRButtonDown = 0x0204;
    public const uint WmMButtonDown = 0x0207;
    public const uint WmMouseWheel = 0x020A;
    public const uint WmMouseHWheel = 0x020E;
    public const uint WmXButtonDown = 0x020B;

    public static bool IsHumanPointerMessage(uint message, uint flags, nuint extraInfo)
    {
        if (DriverEventTag.IsDriverOwned(extraInfo, flags))
        {
            return false;
        }

        return message is WmMouseMove
            or WmLButtonDown
            or WmRButtonDown
            or WmMButtonDown
            or WmMouseWheel
            or WmMouseHWheel
            or WmXButtonDown;
    }

    public static bool IsHumanKeyboardMessage(uint message, uint flags, nuint extraInfo)
    {
        if (DriverEventTag.IsDriverOwned(extraInfo, flags))
        {
            return false;
        }

        return message is EscapeStopDetector.WmKeyDown or EscapeStopDetector.WmSysKeyDown;
    }
}

/// <summary>
/// Snapshot of Windows desktop lock / UAC secure-desktop state.
/// </summary>
public sealed record DesktopSafetyState(
    bool ScreenLocked,
    bool SecureDesktopActive,
    string? Reason)
{
    public bool BlocksAutomation => ScreenLocked || SecureDesktopActive;
}

/// <summary>
/// Detects Windows workstation lock and UAC secure desktop transitions without reading any
/// window contents or credentials.
/// </summary>
public static class DesktopSafetyProbe
{
    private const uint DesktopSwitchDesktop = 0x0100;
    private const uint DesktopReadObjects = 0x0001;
    private const int UoiName = 2;

    public static DesktopSafetyState Evaluate(bool inputDesktopAccessible, string? inputDesktopName, bool sessionLocked)
    {
        if (sessionLocked)
        {
            return new DesktopSafetyState(ScreenLocked: true, SecureDesktopActive: false, Reason: "session_locked");
        }

        if (!inputDesktopAccessible)
        {
            // When the active input desktop is Winlogon (lock screen or UAC prompt),
            // OpenInputDesktop fails with ACCESS_DENIED for standard desktop processes.
            return new DesktopSafetyState(ScreenLocked: false, SecureDesktopActive: true, Reason: "secure_desktop");
        }

        if (!string.IsNullOrEmpty(inputDesktopName) &&
            !string.Equals(inputDesktopName, "Default", StringComparison.OrdinalIgnoreCase))
        {
            bool isWinlogon = string.Equals(inputDesktopName, "Winlogon", StringComparison.OrdinalIgnoreCase);
            return new DesktopSafetyState(
                ScreenLocked: isWinlogon,
                SecureDesktopActive: true,
                Reason: isWinlogon ? "winlogon_desktop" : "non_default_desktop");
        }

        return new DesktopSafetyState(ScreenLocked: false, SecureDesktopActive: false, Reason: null);
    }

    /// <summary>
    /// Reads the live Windows input desktop state safely. On non-Windows hosts returns an unlocked state.
    /// </summary>
    public static DesktopSafetyState ReadCurrent()
    {
        if (!OperatingSystem.IsWindows())
        {
            return new DesktopSafetyState(ScreenLocked: false, SecureDesktopActive: false, Reason: null);
        }

        IntPtr hDesktop = OpenInputDesktop(0, false, DesktopReadObjects | DesktopSwitchDesktop);
        if (hDesktop == IntPtr.Zero)
        {
            return Evaluate(inputDesktopAccessible: false, inputDesktopName: null, sessionLocked: false);
        }

        try
        {
            string? name = ReadDesktopName(hDesktop);
            return Evaluate(inputDesktopAccessible: true, inputDesktopName: name, sessionLocked: false);
        }
        finally
        {
            CloseDesktop(hDesktop);
        }
    }

    private static string? ReadDesktopName(IntPtr hDesktop)
    {
        _ = GetUserObjectInformationW(hDesktop, UoiName, IntPtr.Zero, 0, out uint needed);
        if (needed == 0 || needed > 1024)
        {
            return null;
        }

        IntPtr buffer = Marshal.AllocHGlobal((int)needed);
        try
        {
            if (!GetUserObjectInformationW(hDesktop, UoiName, buffer, needed, out _))
            {
                return null;
            }

            return Marshal.PtrToStringUni(buffer);
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
    }

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr OpenInputDesktop(uint dwFlags, bool fInherit, uint dwDesiredAccess);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool CloseDesktop(IntPtr hDesktop);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool GetUserObjectInformationW(
        IntPtr hObj,
        int nIndex,
        IntPtr pvInfo,
        uint nLength,
        out uint lpnLengthNeeded);
}

/// <summary>
/// Serializes helper safety and input signals into newline-delimited JSON lines matching
/// the cross-platform GOAT 2 computer-use wire contract.
/// </summary>
public static class SafetySignalSerializer
{
    public static string SerializePersonEscapeStop() => "{\"personStop\":\"person_esc\"}\n";

    public static string SerializeHumanInput(HumanInputSource source, long ageMs)
    {
        string kind = source == HumanInputSource.Pointer ? "pointer" : "keyboard";
        long clampedAge = Math.Max(0, ageMs);
        return JsonSerializer.Serialize(new
        {
            humanInput = new
            {
                source = kind,
                ageMs = clampedAge,
            },
        }) + "\n";
    }

    public static string SerializeDesktopSafetyEvent(string watchId, DesktopSafetyState state)
    {
        string eventType = state.ScreenLocked ? "screenLocked" : "secureDesktop";
        return JsonSerializer.Serialize(new
        {
            type = "event",
            watchId,
            @event = new
            {
                type = eventType,
                active = state.BlocksAutomation,
                reason = state.Reason,
                target = new { pid = 0, windowId = 0 },
            },
        }) + "\n";
    }
}

/// <summary>
/// Coalesces high-frequency pointer movement dispatch into a single timer flush per interval
/// (eliminating per-pixel Task.Run storms) while deduplicating only sub-millisecond duplicates
/// and preserving distinct millisecond timestamps across attribution boundaries.
/// </summary>
public sealed class MouseMoveCoalescer : IDisposable
{
    private readonly object _gate = new();
    private readonly Action<long> _emit;
    private readonly TimeSpan _interval;
    private readonly long _minDistinctTicks;
    private readonly int _maxBuffered;
    private Timer? _timer;
    private bool _inWindow;
    private long _lastRecorded;
    private bool _hasLastRecorded;
    private List<long> _pending = new();
    private volatile bool _disposed;

    public MouseMoveCoalescer(
        Action<long> emit,
        TimeSpan interval,
        long? minDistinctTicks = null,
        int maxBuffered = 256)
    {
        _emit = emit;
        _interval = interval;
        _minDistinctTicks = Math.Max(1L, minDistinctTicks ?? Math.Max(1L, Stopwatch.Frequency / 1000L));
        _maxBuffered = Math.Max(2, maxBuffered);
    }

    public void Move(long timestamp)
    {
        bool emitNow = false;
        List<long>? overflowBatch = null;
        lock (_gate)
        {
            if (_disposed) return;
            if (!_inWindow)
            {
                _inWindow = true;
                _lastRecorded = timestamp;
                _hasLastRecorded = true;
                emitNow = true;
                if (_timer is null)
                    _timer = new Timer(Flush, null, _interval, Timeout.InfiniteTimeSpan);
                else
                    _timer.Change(_interval, Timeout.InfiniteTimeSpan);
            }
            else
            {
                if (_hasLastRecorded && timestamp >= _lastRecorded && (timestamp - _lastRecorded) < _minDistinctTicks)
                    return;
                _lastRecorded = timestamp;
                _hasLastRecorded = true;
                if (_pending.Count >= _maxBuffered)
                {
                    overflowBatch = _pending;
                    _pending = new List<long>();
                }
                _pending.Add(timestamp);
            }
        }
        if (emitNow)
        {
            _ = Task.Run(() =>
            {
                if (_disposed) return;
                _emit(timestamp);
            });
        }
        else if (overflowBatch is not null)
        {
            _ = Task.Run(() => EmitBatch(overflowBatch));
        }
    }

    private void Flush(object? state)
    {
        List<long>? batch = null;
        lock (_gate)
        {
            if (_disposed) return;
            if (_pending.Count > 0)
            {
                batch = _pending;
                _pending = new List<long>();
                _timer?.Change(_interval, Timeout.InfiniteTimeSpan);
            }
            else
            {
                _inWindow = false;
                _hasLastRecorded = false;
                _timer?.Dispose();
                _timer = null;
            }
        }
        if (batch is not null) EmitBatch(batch);
    }

    private void EmitBatch(List<long> batch)
    {
        foreach (long timestamp in batch)
        {
            if (_disposed) return;
            _emit(timestamp);
        }
    }

    public void Dispose()
    {
        lock (_gate)
        {
            _disposed = true;
            _inWindow = false;
            _hasLastRecorded = false;
            _timer?.Dispose();
            _timer = null;
            _pending.Clear();
        }
    }
}

/// <summary>
/// Installs Windows low-level keyboard and mouse hooks on a dedicated message-loop thread
/// to emit immediate physical Esc emergency stops and human-input reports.
/// </summary>
public sealed class WindowsInputSignals : IDisposable
{
    private const int WhKeyboardLl = 13;
    private const int WhMouseLl = 14;
    private const uint WmQuit = 0x0012;

    private readonly Action<HumanInputSource, long> _onHumanInput;
    private readonly Action _onEscapeStop;
    private readonly Func<bool> _isActive;
    private readonly object _gate = new();
    private readonly MouseMoveCoalescer _moves;

    private LowLevelHookProc? _keyboardProc;
    private LowLevelHookProc? _mouseProc;
    private IntPtr _keyboardHook;
    private IntPtr _mouseHook;
    private uint _hookThreadId;
    private Thread? _thread;
    private bool _stopped;

    public bool EscapeAvailable { get; private set; }

    public WindowsInputSignals(
        Action<HumanInputSource, long> onHumanInput,
        Action onEscapeStop,
        Func<bool> isActive,
        TimeSpan? moveInterval = null)
    {
        _onHumanInput = onHumanInput;
        _onEscapeStop = onEscapeStop;
        _isActive = isActive;
        _moves = new MouseMoveCoalescer(timestamp =>
            _onHumanInput(HumanInputSource.Pointer, (long)Stopwatch.GetElapsedTime(timestamp).TotalMilliseconds),
            moveInterval ?? TimeSpan.FromMilliseconds(50));
    }

    public void Start()
    {
        if (!OperatingSystem.IsWindows())
        {
            return;
        }

        using var ready = new ManualResetEventSlim(false);
        _thread = new Thread(() =>
        {
            _hookThreadId = GetCurrentThreadId();
            _keyboardProc = KeyboardCallback;
            _mouseProc = MouseCallback;

            _keyboardHook = SetWindowsHookExW(WhKeyboardLl, _keyboardProc, IntPtr.Zero, 0);
            _mouseHook = SetWindowsHookExW(WhMouseLl, _mouseProc, IntPtr.Zero, 0);
            EscapeAvailable = _keyboardHook != IntPtr.Zero;
            ready.Set();

            while (GetMessageW(out MSG msg, IntPtr.Zero, 0, 0) > 0)
            {
                TranslateMessage(ref msg);
                DispatchMessageW(ref msg);
            }

            if (_keyboardHook != IntPtr.Zero)
            {
                UnhookWindowsHookEx(_keyboardHook);
                _keyboardHook = IntPtr.Zero;
            }

            if (_mouseHook != IntPtr.Zero)
            {
                UnhookWindowsHookEx(_mouseHook);
                _mouseHook = IntPtr.Zero;
            }
        })
        {
            IsBackground = true,
            Name = "goat2-cua-windows-signals",
        };
        _thread.Start();
        ready.Wait(TimeSpan.FromSeconds(2));
    }

    public void Dispose()
    {
        uint threadId;
        lock (_gate)
        {
            if (_stopped)
            {
                return;
            }

            _stopped = true;
            threadId = _hookThreadId;
        }

        if (OperatingSystem.IsWindows() && threadId != 0)
        {
            _ = PostThreadMessageW(threadId, WmQuit, UIntPtr.Zero, IntPtr.Zero);
        }

        _thread?.Join(TimeSpan.FromSeconds(1));
        _moves.Dispose();
    }

    // Shared dispatch paths keep classification identical for native hooks and deterministic tests.
    public void DispatchKeyboard(uint message, uint virtualKeyCode, uint flags, nuint extraInfo)
    {
        if (EscapeStopDetector.ShouldStop(message, virtualKeyCode, flags, extraInfo, _isActive()))
            _ = Task.Run(_onEscapeStop);
        else if (HumanInputClassifier.IsHumanKeyboardMessage(message, flags, extraInfo))
        {
            long timestamp = Stopwatch.GetTimestamp();
            _ = Task.Run(() => _onHumanInput(HumanInputSource.Keyboard,
                (long)Stopwatch.GetElapsedTime(timestamp).TotalMilliseconds));
        }
    }

    public void DispatchMouse(uint message, uint flags, nuint extraInfo)
    {
        if (!HumanInputClassifier.IsHumanPointerMessage(message, flags, extraInfo)) return;
        long timestamp = Stopwatch.GetTimestamp();
        if (message == HumanInputClassifier.WmMouseMove)
            _moves.Move(timestamp);
        else
            _ = Task.Run(() => _onHumanInput(HumanInputSource.Pointer,
                (long)Stopwatch.GetElapsedTime(timestamp).TotalMilliseconds));
    }

    private IntPtr KeyboardCallback(int nCode, IntPtr wParam, IntPtr lParam)
    {
        if (nCode >= 0 && !_stopped)
        {
            var info = Marshal.PtrToStructure<KBDLLHOOKSTRUCT>(lParam);
            DispatchKeyboard(unchecked((uint)wParam.ToInt64()), info.vkCode, info.flags, info.dwExtraInfo);
        }
        return CallNextHookEx(_keyboardHook, nCode, wParam, lParam);
    }

    private IntPtr MouseCallback(int nCode, IntPtr wParam, IntPtr lParam)
    {
        if (nCode >= 0 && !_stopped)
        {
            var info = Marshal.PtrToStructure<MSLLHOOKSTRUCT>(lParam);
            DispatchMouse(unchecked((uint)wParam.ToInt64()), info.flags, info.dwExtraInfo);
        }
        return CallNextHookEx(_mouseHook, nCode, wParam, lParam);
    }

    private delegate IntPtr LowLevelHookProc(int nCode, IntPtr wParam, IntPtr lParam);

    [StructLayout(LayoutKind.Sequential)]
    private struct POINT
    {
        public int x;
        public int y;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MSG
    {
        public IntPtr hwnd;
        public uint message;
        public UIntPtr wParam;
        public IntPtr lParam;
        public uint time;
        public POINT pt;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct KBDLLHOOKSTRUCT
    {
        public uint vkCode;
        public uint scanCode;
        public uint flags;
        public uint time;
        public nuint dwExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MSLLHOOKSTRUCT
    {
        public POINT pt;
        public uint mouseData;
        public uint flags;
        public uint time;
        public nuint dwExtraInfo;
    }

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr SetWindowsHookExW(int idHook, LowLevelHookProc lpfn, IntPtr hMod, uint dwThreadId);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool UnhookWindowsHookEx(IntPtr hhk);

    [DllImport("user32.dll")]
    private static extern IntPtr CallNextHookEx(IntPtr hhk, int nCode, IntPtr wParam, IntPtr lParam);

    [DllImport("user32.dll")]
    private static extern int GetMessageW(out MSG lpMsg, IntPtr hWnd, uint wMsgFilterMin, uint wMsgFilterMax);

    [DllImport("user32.dll")]
    private static extern bool TranslateMessage(ref MSG lpMsg);

    [DllImport("user32.dll")]
    private static extern IntPtr DispatchMessageW(ref MSG lpMsg);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool PostThreadMessageW(uint idThread, uint msg, UIntPtr wParam, IntPtr lParam);

    [DllImport("kernel32.dll")]
    private static extern uint GetCurrentThreadId();
}
