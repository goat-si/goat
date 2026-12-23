import Foundation

/// Reads the clipboard writes a terminal program prints (OSC 52, ESC ] 52 ; <targets> ; <base64> ended by BEL or ESC \).
/// A port of apps/web/src/terminal/osc52.ts with its limits. It refuses reads ("?"), clears, unknown targets, malformed
/// base64, more than 100 KiB of text and anything that is not UTF-8. Only the 7-bit form counts, because the 8-bit control
/// bytes also occur inside Korean and emoji characters.
struct TerminalOSC52Scanner {
    static let maxBytes = 100 * 1024
    static let maxBase64Bytes = (maxBytes + 2) / 3 * 4
    static let maxTargetBytes = 16

    private enum State {
        case ground, escape, code0, code1, codeEnd, target, data, dataEscape, ignored, ignoredEscape
    }

    private var state = State.ground
    private var target: [UInt8] = []
    private var data: [UInt8] = []

    /// The texts whose sequences end in this chunk, in order.
    mutating func scan(_ bytes: Data) -> [String] {
        var writes: [String] = []
        bytes.withUnsafeBytes { (buffer: UnsafeRawBufferPointer) in
            var index = 0
            while index < buffer.count {
                if state == .ground {
                    // Most output has no escape at all, so jump to the next one.
                    guard let next = buffer[index...].firstIndex(of: 0x1B) else { return }
                    index = next
                }
                step(buffer[index], &writes)
                index += 1
            }
        }
        return writes
    }

    /// Forgets a sequence that has not ended.
    mutating func reset() { enter(.ground) }

    private mutating func enter(_ next: State) {
        target.removeAll()
        data.removeAll()
        state = next
    }

    private mutating func finish(_ writes: inout [String]) {
        if let text = Self.decode(target: target, data: data) { writes.append(text) }
        enter(.ground)
    }

    private mutating func step(_ byte: UInt8, _ writes: inout [String]) {
        // CAN and SUB end any sequence.
        if byte == 0x18 || byte == 0x1A { return enter(.ground) }
        let bell: UInt8 = 0x07, escape: UInt8 = 0x1B
        switch state {
        case .ground:
            if byte == escape { state = .escape }
        case .escape:
            if byte == UInt8(ascii: "]") { enter(.code0) } else if byte != escape { state = .ground }
        case .code0: expect(byte, UInt8(ascii: "5"), then: .code1)
        case .code1: expect(byte, UInt8(ascii: "2"), then: .codeEnd)
        case .codeEnd: expect(byte, UInt8(ascii: ";"), then: .target)
        case .target:
            if byte == UInt8(ascii: ";") {
                state = .data
            } else if byte == bell {
                enter(.ground)
            } else if byte == escape {
                enter(.ignoredEscape)
            } else if target.count < Self.maxTargetBytes, Self.isTarget(byte) {
                target.append(byte)
            } else {
                enter(.ignored)
            }
        case .data:
            if byte == bell {
                finish(&writes)
            } else if byte == escape {
                state = .dataEscape
            } else if data.count < Self.maxBase64Bytes, byte <= 0x7F {
                data.append(byte)
            } else {
                enter(.ignored)
            }
        case .dataEscape:
            if byte == UInt8(ascii: "\\") {
                finish(&writes)
            } else {
                enter(byte == UInt8(ascii: "]") ? .code0 : byte == escape ? .escape : .ground)
            }
        case .ignored:
            if byte == bell { state = .ground } else if byte == escape { state = .ignoredEscape }
        case .ignoredEscape:
            enter(byte == UInt8(ascii: "]") ? .code0 : byte == escape ? .escape : .ground)
        }
    }

    private mutating func expect(_ byte: UInt8, _ wanted: UInt8, then next: State) {
        state = byte == wanted ? next : byte == 0x07 ? .ground : byte == 0x1B ? .ignoredEscape : .ignored
    }

    private static func isTarget(_ byte: UInt8) -> Bool {
        byte == UInt8(ascii: "c") || byte == UInt8(ascii: "p") || byte == UInt8(ascii: "s")
            || (UInt8(ascii: "0")...UInt8(ascii: "7")).contains(byte)
    }

    /// The text of one write, or nil when it is refused.
    static func decode(target: [UInt8], data: [UInt8]) -> String? {
        guard target.count <= maxTargetBytes, target.allSatisfy(isTarget),
              !data.isEmpty, data.count <= maxBase64Bytes, data.count % 4 == 0,
              let bytes = Data(base64Encoded: Data(data)), !bytes.isEmpty, bytes.count <= maxBytes,
              // Foundation accepts stray bits in the last group; the canonical form is the only one that comes back equal.
              bytes.base64EncodedData() == Data(data) else { return nil }
        return String(data: bytes, encoding: .utf8)
    }
}

/// Decides when a program's clipboard write reaches this phone's clipboard: never from replayed history, and only while the
/// person has this terminal on screen and can type in it.
struct TerminalProgramClipboard {
    private var scanner = TerminalOSC52Scanner()

    /// The text to put on the clipboard after this output. Only the latest write of a chunk counts.
    mutating func output(_ bytes: Data, isLive: Bool, isWatched: Bool) -> String? {
        guard isLive else {
            scanner.reset()
            return nil
        }
        let latest = scanner.scan(bytes).last
        return isWatched ? latest : nil
    }
}
