import Foundation

/// MCP app calls for one thread. `environmentID` names the paired machine whose own connection carries the frame (the live
/// client's socket for that machine); it is never written into a frame. A paired phone reaches every machine itself, and the host
/// refuses `machine` on `mcp_app_request` from a phone (`crates/goat2-host-ws/src/ws/phone_policy.rs:132-140`, LocalUiOnly).
/// `GoatMcpAppWire` builds the exact parameters.
public protocol GoatCoreMcpAppClient: Sendable {
    func mcpAppRequest(_ target: GoatMcpAppTarget, _ request: GoatMcpAppRequest) async throws -> Data
    func mcpAppAssetURL(threadID: String, environmentID: String?, attachmentID: String) async throws -> GoatMcpAppAssetURL
    func mcpAppToolCall(threadID: String, environmentID: String?, itemID: String, runID: String?) async throws -> GoatMcpAppToolCall
}

public struct GoatMcpAppTarget: Sendable, Equatable {
    public let threadID: String
    public let itemID: String
    /// The connection to send on (see `GoatCoreMcpAppClient`); never serialized.
    public let environmentID: String?
    public init(threadID: String, itemID: String, environmentID: String?) {
        self.threadID = threadID; self.itemID = itemID; self.environmentID = environmentID
    }
}

public enum GoatMcpAppRequest: Sendable, Equatable {
    case callTool(name: String, arguments: Data)
    case toolInfo(name: String)
    case readResource(uri: String)
    case updateModelContext(conversationThreadID: String, content: Data?, structuredContent: Data?)
}

public struct GoatMcpAppAssetURL: Sendable, Equatable {
    public let url: URL
    public let expiresAt: Date
    public init(url: URL, expiresAt: Date) { self.url = url; self.expiresAt = expiresAt }
}

public struct GoatMcpAppToolCall: Sendable, Equatable {
    public let arguments: Data?
    public let result: Data?
    public init(arguments: Data?, result: Data?) { self.arguments = arguments; self.result = result }
}

public struct GoatMcpAppCsp: Sendable, Hashable {
    public let connectDomains: [String]?
    public let resourceDomains: [String]?
    public let frameDomains: [String]?
    public let baseUriDomains: [String]?
    public init(connectDomains: [String]? = nil, resourceDomains: [String]? = nil, frameDomains: [String]? = nil, baseUriDomains: [String]? = nil) {
        self.connectDomains = connectDomains; self.resourceDomains = resourceDomains
        self.frameDomains = frameDomains; self.baseUriDomains = baseUriDomains
    }
}

public struct GoatMcpAppPermissions: Sendable, Hashable {
    public let camera: Bool
    public let microphone: Bool
    public let geolocation: Bool
    public let clipboardWrite: Bool
    public init(camera: Bool = false, microphone: Bool = false, geolocation: Bool = false, clipboardWrite: Bool = false) {
        self.camera = camera; self.microphone = microphone; self.geolocation = geolocation; self.clipboardWrite = clipboardWrite
    }
}

public struct GoatMcpAppReference: Sendable, Hashable {
    public let attachmentID: String
    public let server: String
    public let tool: String
    public let resourceURI: String
    public let csp: GoatMcpAppCsp?
    public let permissions: GoatMcpAppPermissions?
    public let prefersBorder: Bool?
    public let sourceThreadID: String
    public let itemID: String
    public let runID: String?
    public let itemRevision: String?
    public init(attachmentID: String, server: String, tool: String, resourceURI: String, csp: GoatMcpAppCsp? = nil,
                permissions: GoatMcpAppPermissions? = nil, prefersBorder: Bool? = nil, sourceThreadID: String,
                itemID: String, runID: String? = nil, itemRevision: String? = nil) {
        self.attachmentID = attachmentID; self.server = server; self.tool = tool; self.resourceURI = resourceURI
        self.csp = csp; self.permissions = permissions; self.prefersBorder = prefersBorder
        self.sourceThreadID = sourceThreadID; self.itemID = itemID; self.runID = runID; self.itemRevision = itemRevision
    }
}
