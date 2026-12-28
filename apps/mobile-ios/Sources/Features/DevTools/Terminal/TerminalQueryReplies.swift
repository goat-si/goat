import Foundation

// A program can ask its terminal questions (device attributes, cursor position, colors), and Ghostty answers them. History
// the host replays holds old questions whose program is gone. An answer to one of those is typed into the shell.

/// Decides when the surface may answer. Closed from each attach until the host's `terminal_resized`, which it sends right
/// after the replay (goat2-host-ports terminal/ws/output.rs).
struct TerminalReplayGate: Equatable {
    /// Hosts from before 2026-12-07 send no `terminal_resized`. For them the replay ends when the output pauses this long...
    static let quietSeconds: TimeInterval = 2
    /// ...or after this long, so that a program that never pauses still gets its answers.
    static let maximumSeconds: TimeInterval = 10

    private(set) var isOpen = false
    private var attachedAt: TimeInterval
    private var lastOutputAt: TimeInterval

    init(now: TimeInterval) {
        attachedAt = now
        lastOutputAt = now
    }

    /// When the gate opens without the host's frame; nil when it is open.
    var opensAt: TimeInterval? { isOpen ? nil : min(lastOutputAt + Self.quietSeconds, attachedAt + Self.maximumSeconds) }

    mutating func output(now: TimeInterval) { lastOutputAt = now }

    mutating func receive(_ event: LiveTerminalLifecycleEvent, now: TimeInterval) {
        switch event {
        case .resumed, .transportDisconnected: self = TerminalReplayGate(now: now)
        case .resized: isOpen = true
        case .statusChanged, .exited, .transportReconnected: break
        }
    }

    mutating func tick(now: TimeInterval) {
        if let opensAt, now >= opensAt { isOpen = true }
    }
}

/// Runs the gate of one subscription and reports each change.
@MainActor
final class TerminalReplayControl {
    private var gate: TerminalReplayGate
    private var timer: Task<Void, Never>?
    private let onChange: (Bool) -> Void

    init(onChange: @escaping (_ answersQueries: Bool) -> Void) {
        gate = TerminalReplayGate(now: Self.now)
        self.onChange = onChange
        armTimer()
    }

    /// Plain: an isolated deinit aborts on iOS 26.0 when the last owner lets go outside a task.
    deinit { timer?.cancel() }

    func receivedOutput() { gate.output(now: Self.now) }

    func received(_ event: LiveTerminalLifecycleEvent) { update { $0.receive(event, now: Self.now) } }

    func stop() {
        timer?.cancel()
        timer = nil
    }

    private static var now: TimeInterval { TimeInterval(DispatchTime.now().uptimeNanoseconds) / 1_000_000_000 }

    private func update(_ change: (inout TerminalReplayGate) -> Void) {
        let wasOpen = gate.isOpen
        change(&gate)
        if gate.isOpen != wasOpen { onChange(gate.isOpen) }
        if gate.isOpen { stop() } else if timer == nil { armTimer() }
    }

    private func armTimer() {
        timer = Task { [weak self] in
            while !Task.isCancelled {
                guard let opensAt = self?.gate.opensAt else { return }
                try? await Task.sleep(for: .seconds(max(0.05, opensAt - Self.now)))
                guard !Task.isCancelled else { return }
                self?.update { $0.tick(now: Self.now) }
            }
        }
    }
}

/// Marks where the replay ends in Ghostty's answers. Ghostty queues every answer behind the messages that already wait for its
/// I/O thread, so a write callback set after the replay still gets the answers to it. This query goes in after the callback,
/// and its answer comes after all of those.
enum TerminalReplayFence {
    /// DECRQM for a private mode that no terminal has. It changes nothing.
    static let query = Data("\u{1B}[?30023$p".utf8)
    static let answer = Data("\u{1B}[?30023;0$y".utf8)

    /// False while the output stops inside an escape sequence or a character, which the query would break. An ESC ends what
    /// came before it, so only the bytes from the last one matter.
    static func canFollow(_ output: Data) -> Bool {
        guard let escape = output.lastIndex(of: 0x1B) else { return endsWithWholeCharacter(output) }
        let sequence = output[(escape + 1)...]
        guard let kind = sequence.first else { return false }
        let end: Data.Index?
        switch kind {
        case UInt8(ascii: "["):
            end = sequence.dropFirst().firstIndex { (0x40...0x7E).contains($0) }
        case UInt8(ascii: "]"), UInt8(ascii: "P"), UInt8(ascii: "X"), UInt8(ascii: "^"), UInt8(ascii: "_"):
            // OSC, DCS, SOS, PM and APC run to a BEL or to the next ESC, and this is the last one.
            end = sequence.firstIndex(of: 0x07)
        default:
            end = sequence.firstIndex { !(0x20...0x2F).contains($0) }
        }
        guard let end else { return false }
        return endsWithWholeCharacter(output[(end + 1)...])
    }

    private static func endsWithWholeCharacter(_ output: Data) -> Bool {
        let continuation = output.reversed().prefix(3).prefix { $0 & 0xC0 == 0x80 }.count
        guard let lead = output.dropLast(continuation).last else { return true }
        let length = lead >= 0xF0 ? 4 : lead >= 0xE0 ? 3 : lead >= 0xC0 ? 2 : 1
        return continuation >= length - 1
    }
}

/// Carries Ghostty's answers from its I/O thread to the main queue. It drops everything before the answer to
/// `TerminalReplayFence`. Closing it also drops the answers already on their way, so none reaches a surface, or a shell, that
/// came after the question.
final class TerminalReplySink: @unchecked Sendable {
    private let lock = NSLock()
    private var isOpen = true
    private var isReplayOver = false
    private let deliver: @MainActor (String) -> Void

    init(deliver: @escaping @MainActor (String) -> Void) { self.deliver = deliver }

    /// Any thread.
    func receive(_ bytes: Data) {
        let live = lock.withLock { () -> Data in
            if isReplayOver { return bytes }
            guard let fence = bytes.range(of: TerminalReplayFence.answer) else { return Data() }
            isReplayOver = true
            return bytes[fence.upperBound...]
        }
        guard let reply = String(data: live, encoding: .utf8), !reply.isEmpty else { return }
        DispatchQueue.main.async {
            guard self.lock.withLock({ self.isOpen }) else { return }
            self.deliver(reply)
        }
    }

    func close() { lock.withLock { isOpen = false } }
}
