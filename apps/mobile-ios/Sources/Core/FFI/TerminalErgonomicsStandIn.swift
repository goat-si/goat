#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for `terminal_ergonomics.rs` where the Rust core is not linked, which is only `swift test` on a Mac. The app never
// compiles this part. It has the generated names. `TerminalErgonomicsTests` replays the vectors of the Rust tests.

struct FfiTerminalBarKey: Sendable, Equatable, Hashable {
    var id: String
    var bytes: String?
}

func terminalKeyBar(isMac: Bool) -> [FfiTerminalBarKey] {
    let sends: [(String, String)] = [
        ("up", "\u{1b}[A"), ("down", "\u{1b}[B"), ("left", "\u{1b}[D"), ("right", "\u{1b}[C"), ("escape", "\u{1b}"),
        ("tab", "\t"), ("ctrl_c", "\u{3}"), ("tilde", "~"), ("pipe", "|"), ("slash", "/"), ("dash", "-"),
        ("home", "\u{1b}[H"), ("end", "\u{1b}[F"), ("page_up", "\u{1b}[5~"), ("page_down", "\u{1b}[6~"),
        ("shift_tab", "\u{1b}[Z"), ("shift_left", "\u{1b}[1;2D"),
    ]
    let bytes = Dictionary(uniqueKeysWithValues: sends)
    let order = ["up", "down", "left", "right", "escape"] + (isMac ? ["cmd", "ctrl"] : ["ctrl", "alt"]) + [
        "tab", "ctrl_c", "paste", "clear", "tilde", "pipe", "slash", "dash", "home", "end", "page_up", "page_down",
        "shift_tab", "shift_left", "compose", "browse",
    ]
    return order.map { FfiTerminalBarKey(id: $0, bytes: bytes[$0]) }
}

func terminalPinchFontSize(startPt: Double, scale: Double) -> Double {
    let scale = scale.isFinite && scale > 0 ? scale : 1
    let snapped = (startPt * scale / 0.5).rounded() * 0.5
    return snapped.isNaN ? 6 : min(14, max(6, snapped))
}
#endif
