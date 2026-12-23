import Foundation
import Security
import SwiftUI

#if canImport(WebKit)
import WebKit
#endif
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// MARK: - Render Mode, Chrome Style & Navigation Policy

/// Supported sandboxed WebView rendering modes matching shipping GOAT 2 Mobile RN renderers.
public enum LiveHtmlRenderMode: String, Sendable, Equatable, Hashable {
    case liveHtml = "live-html"
    case svg = "svg"
    case htmlRender = "html.render"
    case mcpApp = "mcp-app"

    public var displayTitle: String {
        switch self {
        case .liveHtml: return "Live Visual"
        case .svg: return "SVG Visual"
        case .htmlRender: return "HTML Render"
        case .mcpApp: return "MCP App"
        }
    }
}

/// Visual chrome wrapper mode decoupled from `fullscreen` LRU bypass so embedded views stay LRU-bounded.
public enum LiveHtmlChromeStyle: Sendable, Equatable {
    /// Standalone card with header bar, expand affordance, and `16pt` border.
    case card
    /// Borderless embedded frame hosted inside another card (e.g. `MermaidDiagramView`); still obeys LRU pool.
    case embedded
    /// A page of its own that fills its container and scrolls itself (an HTML artifact): no card, no height cap, no LRU pool.
    case document
}

/// Fail-closed navigation decision for sandboxed WebView requests.
public enum LiveHtmlNavigationDecision: Sendable, Equatable {
    case allow
    case openExternal(URL)
    case block
}

/// Payload handed to the host fullscreen sheet when the user taps the expand action.
public struct LiveHtmlExpandPayload: Sendable, Equatable {
    public let title: String
    public let mode: LiveHtmlRenderMode
    public let fragment: String
    public let sourceURL: URL?

    public init(title: String, mode: LiveHtmlRenderMode, fragment: String, sourceURL: URL? = nil) {
        self.title = title
        self.mode = mode
        self.fragment = fragment
        self.sourceURL = sourceURL
    }
}

/// Preserves JSON-RPC request ID type (`number` vs `string`) so `"1"` and `1` never collide.
public enum McpAppRequestID: Sendable, Equatable, Hashable {
    case string(String)
    case number(Int64)

    public var jsonValue: Any {
        switch self {
        case .string(let value): return value
        case .number(let value): return NSNumber(value: value)
        }
    }
}

/// Inbound JSON-RPC / host-bridge messages emitted by an `McpApp` sandboxed WebView.
public enum McpAppBridgeMessage: Sendable, Equatable {
    case initialized(id: McpAppRequestID?, protocolVersion: String?)
    case sizeChanged(height: CGFloat)
    case toolCall(id: McpAppRequestID, name: String, argumentsJSON: String)
    case openLink(URL)
    case requestDisplayMode(String)
    case sendPrompt(String)
    case teardownRequested
}

/// Main-actor controller enabling hosts to push JSON-RPC responses/tool results into a live `McpApp` WebView.
/// Supports token-scoped attachment stacking so opening and closing a fullscreen sheet never severs the
/// still-mounted inline WebView's delivery channel.
@MainActor
public final class LiveHtmlMcpChannel: ObservableObject {
    private var attachments: [(id: UUID, sender: (String) -> Void)] = []
    private let legacyAttachmentID = UUID()

    public init() {}

    func attach(_ sender: ((String) -> Void)?) {
        if let sender {
            attach(id: legacyAttachmentID, sender: sender)
        } else {
            detach(id: legacyAttachmentID)
        }
    }

    func attach(id: UUID, sender: @escaping (String) -> Void) {
        attachments.removeAll { $0.id == id }
        attachments.append((id: id, sender: sender))
    }

    func detach(id: UUID) {
        attachments.removeAll { $0.id == id }
    }

    /// Delivers a JSON-RPC object (`result` / `error` / notification) into the active mounted WebView.
    public func sendJSONRPC(_ object: [String: Any]) {
        let script = LiveHtmlDocumentBuilder.buildMcpAppDeliveryScript(jsonRPCObject: object)
        attachments.last?.sender(script)
    }
}

