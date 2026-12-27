import Foundation
import UniformTypeIdentifiers
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Clipboard sensitivity policy for P2-9 hygiene.
public enum GoatClipboardSensitivity: Sendable, Equatable {
    /// Ordinary non-sensitive text (normal pasteboard write).
    case standard
    /// Always treat as sensitive: `localOnly: true` + expiring pasteboard item (`ttl` seconds).
    case sensitive(ttl: TimeInterval = 60)
    /// Inspects text for high-confidence secrets (`ComposerSecretScanner` + `PushSecretRedactor`)
    /// and automatically upgrades to `localOnly: true` + `expirationDate` when a secret is detected.
    case auto(ttl: TimeInterval = 60)
}

/// Recorded pasteboard write options for deterministic unit testing.
public struct GoatPasteboardWriteOptions: Sendable, Equatable {
    public let localOnly: Bool
    public let expirationDate: Date?

    public init(localOnly: Bool, expirationDate: Date?) {
        self.localOnly = localOnly
        self.expirationDate = expirationDate
    }
}

/// Injectable platform pasteboard seam.
public protocol GoatPasteboardWriting: Sendable {
    func writePlainText(_ text: String, options: GoatPasteboardWriteOptions)
}

/// Production iOS/macOS pasteboard writer applying `.localOnly` + `.expirationDate` on iOS
/// and `TransientType` + `ConcealedType` on macOS for sensitive items.
public struct SystemGoatPasteboardWriter: GoatPasteboardWriting {
    public static let shared = SystemGoatPasteboardWriter()

    public init() {}

    public func writePlainText(_ text: String, options: GoatPasteboardWriteOptions) {
        #if canImport(UIKit)
        if options.localOnly || options.expirationDate != nil {
            var pbOptions: [UIPasteboard.OptionsKey: Any] = [:]
            if options.localOnly { pbOptions[.localOnly] = true }
            if let expiry = options.expirationDate { pbOptions[.expirationDate] = expiry }
            UIPasteboard.general.setItems([[UTType.plainText.identifier: text]], options: pbOptions)
        } else {
            UIPasteboard.general.string = text
        }
        #elseif canImport(AppKit)
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(text, forType: .string)
        if options.localOnly || options.expirationDate != nil {
            pb.setData(Data(), forType: NSPasteboard.PasteboardType("org.nspasteboard.TransientType"))
            pb.setData(Data(), forType: NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType"))
        }
        #endif
    }
}

/// Centralized clipboard helper enforcing `localOnly` + expiring `UIPasteboard` items for
/// sensitive copies (terminal output, secret-bearing files/diffs/artifacts).
public enum GoatSecurePasteboard {
    public static let defaultSensitiveTTL: TimeInterval = 60

    @discardableResult
    public static func copy(
        _ text: String,
        sensitivity: GoatClipboardSensitivity = .auto(),
        now: Date = Date(),
        writer: any GoatPasteboardWriting = SystemGoatPasteboardWriter.shared
    ) -> GoatPasteboardWriteOptions {
        let options = resolvedOptions(for: text, sensitivity: sensitivity, now: now)
        writer.writePlainText(text, options: options)
        return options
    }

    public static func resolvedOptions(
        for text: String,
        sensitivity: GoatClipboardSensitivity,
        now: Date = Date()
    ) -> GoatPasteboardWriteOptions {
        switch sensitivity {
        case .standard:
            return GoatPasteboardWriteOptions(localOnly: false, expirationDate: nil)
        case .sensitive(let ttl):
            let clamped = max(1, ttl)
            return GoatPasteboardWriteOptions(localOnly: true, expirationDate: now.addingTimeInterval(clamped))
        case .auto(let ttl):
            let containsSecret = ComposerSecretScanner.containsSecret(text) || PushSecretRedactor.containsSecret(text)
            if containsSecret {
                let clamped = max(1, ttl)
                return GoatPasteboardWriteOptions(localOnly: true, expirationDate: now.addingTimeInterval(clamped))
            }
            return GoatPasteboardWriteOptions(localOnly: false, expirationDate: nil)
        }
    }
}
