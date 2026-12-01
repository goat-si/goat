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
        Func<bool> isActive)
    {
        _onHumanInput = onHumanInput;
        _onEscapeStop = onEscapeStop;
        _isActive = isActive;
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
    }

    private IntPtr KeyboardCallback(int nCode, IntPtr wParam, IntPtr lParam)
    {
        if (nCode >= 0 && !_stopped)
        {
            var info = Marshal.PtrToStructure<KBDLLHOOKSTRUCT>(lParam);
            uint message = unchecked((uint)wParam.ToInt64());
            if (EscapeStopDetector.ShouldStop(message, info.vkCode, info.flags, info.dwExtraInfo, _isActive()))
            {
                Task.Run(_onEscapeStop);
            }
            else if (HumanInputClassifier.IsHumanKeyboardMessage(message, info.flags, info.dwExtraInfo))
            {
                long timestamp = Stopwatch.GetTimestamp();
                Task.Run(() =>
                {
                    long ageMs = (long)Stopwatch.GetElapsedTime(timestamp).TotalMilliseconds;
                    _onHumanInput(HumanInputSource.Keyboard, ageMs);
                });
            }
        }

        return CallNextHookEx(_keyboardHook, nCode, wParam, lParam);
    }

    private IntPtr MouseCallback(int nCode, IntPtr wParam, IntPtr lParam)
    {
        if (nCode >= 0 && !_stopped)
        {
            var info = Marshal.PtrToStructure<MSLLHOOKSTRUCT>(lParam);
            uint message = unchecked((uint)wParam.ToInt64());
            if (HumanInputClassifier.IsHumanPointerMessage(message, info.flags, info.dwExtraInfo))
            {
                long timestamp = Stopwatch.GetTimestamp();
                Task.Run(() =>
                {
                    long ageMs = (long)Stopwatch.GetElapsedTime(timestamp).TotalMilliseconds;
                    _onHumanInput(HumanInputSource.Pointer, ageMs);
                });
            }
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
