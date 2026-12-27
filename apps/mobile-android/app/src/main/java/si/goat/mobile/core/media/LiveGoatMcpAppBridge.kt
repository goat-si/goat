package si.goat.mobile.core.media

import android.util.Base64
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.ThreadItemIds
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.devtools.mcpapp.MCP_APP_MAX_DOWNLOAD_BYTES
import si.goat.mobile.features.devtools.mcpapp.McpAppLoopbackServer
import si.goat.mobile.features.devtools.mcpapp.isAllowedMcpAppExternalUrl

/**
 * MCP App resolution (`P0-18`, `S5-01`) and JSON-RPC 2.0 session bridge (`S5-02`: `tool_info`
 * confirmation gate, host-pinned `conversationThreadId`, 25 MB download cap) extracted from
 * [LiveGoatRichContentHost].
 */
internal class LiveGoatMcpAppBridge(
    private val host: LiveGoatRichContentHost,
) {
    private val mcpServerNameByItem = ConcurrentHashMap<String, String>()
    private val mcpToolCallByItem = ConcurrentHashMap<String, McpAppToolCallPayload>()

    private data class McpAppToolCallPayload(val arguments: JSONObject, val result: JSONObject?)

    private data class McpAppItemMeta(
        val server: String?,
        val attachmentId: String?,
        val allow: String?,
        val frameDomains: List<String>,
        val toolArguments: JSONObject = JSONObject(),
        val toolResult: JSONObject? = null,
    )

    suspend fun resolveMcpApp(
        environmentId: String,
        threadId: String,
        itemId: String,
        revision: String?,
    ): HostCallResult<McpAppDocument> {
        val cleanItemId = itemId.trim()
        if (cleanItemId.isEmpty()) return HostCallResult.Failure(HostCallError(code = "invalid_request", message = "Missing MCP app item id."))
        val route = host.resolveMediaRoute(environmentId, threadId)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        if (route.rawThreadId.isBlank()) {
            return HostCallResult.Failure(HostCallError(code = "invalid_request", message = "Missing thread id for MCP app."))
        }

        var serverName = "MCP App"
        var allowAttr = ""
        var frameDomains: List<String> = emptyList()
        var attachmentId = cleanItemId
        var toolCallPayload: McpAppToolCallPayload? = null

        val itemParams = JSONObject().put("threadId", route.rawThreadId).putItem(route.rawThreadId, cleanItemId).withRemoteMachine(route)
            .apply { ThreadItemIds.source(route.rawThreadId, cleanItemId)?.let { put("runId", it.runId) } }
        val itemRes = host.directRpc(route.transportEnvironmentId, "get_turn_item", itemParams)
        if (itemRes is HostCallResult.Success) {
            parseMcpAppItemMeta(itemRes.value)?.let { meta ->
                meta.server?.takeIf { it.isNotBlank() }?.let { serverName = it }
                meta.allow?.let { allowAttr = it }
                if (meta.frameDomains.isNotEmpty()) frameDomains = meta.frameDomains
                meta.attachmentId?.takeIf { it.isNotBlank() }?.let { attachmentId = it }
                toolCallPayload = McpAppToolCallPayload(meta.toolArguments, meta.toolResult)
            }
        }
        val itemCacheKey = "${route.transportEnvironmentId}:${route.rawThreadId}:$cleanItemId"
        mcpServerNameByItem[itemCacheKey] = serverName
        if (toolCallPayload != null) mcpToolCallByItem[itemCacheKey] = toolCallPayload!! else mcpToolCallByItem.remove(itemCacheKey)

        val assetParams = JSONObject().put("threadId", route.rawThreadId).put("attachmentId", attachmentId).withRemoteMachine(route)
        val minted = host.directRpc(route.transportEnvironmentId, "create_asset_url", assetParams)
        if (minted is HostCallResult.Failure) return minted
        val mintedJson = (minted as HostCallResult.Success).value
        val assetObj = mintedJson.unwrapPayload("assetUrl")
        val relativeUrl = host.extractRelativeAssetUrl(mintedJson)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
        val expiresAtMs = assetObj.optLong("expiresAt", 0L)
            .takeIf { it > System.currentTimeMillis() }
            ?: (System.currentTimeMillis() + DEFAULT_MCP_LOOPBACK_TTL_MS)

        if (isAllowedMcpAppExternalUrl(relativeUrl)) {
            return HostCallResult.Success(McpAppDocument(serverName, relativeUrl, allowAttr, frameDomains))
        }
        if (!LiveGoatRichContentHost.isAllowedRichAssetPath(relativeUrl)) {
            return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
        }
        val fetchPath = host.appendMachineQueryIfNeeded(relativeUrl, route.remoteMachine?.first)
        val downloaded = host.downloadAssetPayload(route.transportEnvironmentId, fetchPath, "app.html", "text/html; charset=utf-8")
        if (downloaded is HostCallResult.Failure) return downloaded
        val payload = (downloaded as HostCallResult.Success).value
        val loopbackUrl = try {
            McpAppLoopbackServer.shared.register(
                bytes = payload.bytes,
                contentType = payload.mimeType.ifBlank { "text/html; charset=utf-8" },
                filename = payload.name.ifBlank { "$attachmentId.html" },
                frameDomains = frameDomains,
                expiresAtMs = expiresAtMs,
            )
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED, message = error.message))
        }
        return HostCallResult.Success(McpAppDocument(serverName, loopbackUrl, allowAttr, frameDomains))
    }

    suspend fun openMcpAppSession(
        environmentId: String,
        threadId: String,
        conversationThreadId: String,
        itemId: String,
        bridge: McpAppBridge,
    ): HostCallResult<McpAppSession> {
        val route = host.resolveMediaRoute(environmentId, threadId)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        if (route.rawThreadId.isBlank()) return HostCallResult.Failure(HostCallError(code = "invalid_request", message = "Missing thread id."))
        val convRoute = host.resolveMediaRoute(environmentId, conversationThreadId) ?: route
        val rawConvTid = convRoute.rawThreadId.ifBlank { route.rawThreadId }
        val itemCacheKey = "${route.transportEnvironmentId}:${route.rawThreadId}:${itemId.trim()}"
        val serverName = mcpServerNameByItem[itemCacheKey] ?: "MCP App"
        val initialToolCall = mcpToolCallByItem[itemCacheKey]

        val session = object : McpAppSession {
            @Volatile private var closed = false
            @Volatile private var toolCallSent = false

            private fun notify(method: String, params: JSONObject) {
                if (!closed) bridge.postToApp(JSONObject().put("jsonrpc", "2.0").put("method", method).put("params", params).toString())
            }

            private fun replyResult(id: Any?, result: Any) {
                if (!closed && id != null) bridge.postToApp(JSONObject().put("jsonrpc", "2.0").put("id", id).put("result", result).toString())
            }

            private fun replyError(id: Any?, code: Int, message: String) {
                if (!closed && id != null) {
                    bridge.postToApp(JSONObject().put("jsonrpc", "2.0").put("id", id).put("error", JSONObject().put("code", code).put("message", message)).toString())
                }
            }

            override fun receive(message: String, userActivated: Boolean) {
                if (closed) return
                val reqObj = runCatching { JSONObject(message) }.getOrNull() ?: return
                val id = reqObj.opt("id")?.takeUnless { it === JSONObject.NULL }
                val method = reqObj.optString("method").trim()
                val params = reqObj.optJSONObject("params") ?: JSONObject()

                if (method.isEmpty()) {
                    val op = reqObj.optString("op").trim()
                    if (op.isNotEmpty()) host.runtime.scope.launch { handleLegacyOp(op, reqObj, id) }
                    return
                }
                when (method) {
                    "ui/initialize" -> replyResult(
                        id,
                        JSONObject()
                            .put("protocolVersion", params.optString("protocolVersion").trim().ifEmpty { "2026-01-26" })
                            .put("hostInfo", JSONObject().put("name", "goat2").put("version", "2.0.0"))
                            .put(
                                "hostCapabilities",
                                JSONObject()
                                    .put("openLinks", JSONObject())
                                    .put("serverTools", JSONObject())
                                    .put("serverResources", JSONObject())
                                    .put("updateModelContext", JSONObject().put("text", JSONObject()))
                                    .put("message", JSONObject().put("text", JSONObject()))
                                    .put("downloadFile", JSONObject()),
                            )
                            .put("hostContext", serializeHostContext(bridge.hostContext())),
                    )
                    "ping" -> replyResult(id, JSONObject())
                    "ui/notifications/initialized" -> if (!toolCallSent) {
                        toolCallSent = true
                        val toolCall = initialToolCall ?: mcpToolCallByItem[itemCacheKey]
                        if (toolCall != null) {
                            notify("ui/notifications/tool-input", JSONObject().put("arguments", toolCall.arguments))
                            toolCall.result?.let { notify("ui/notifications/tool-result", it) }
                        }
                    }
                    "ui/notifications/size-changed" -> Unit
                    "tools/call" -> host.runtime.scope.launch { handleToolsCall(id, params) }
                    "resources/read" -> host.runtime.scope.launch { handleResourcesRead(id, params) }
                    "ui/update-model-context" -> host.runtime.scope.launch { handleUpdateModelContext(id, params) }
                    "ui/open-link" -> host.runtime.scope.launch { handleOpenLink(id, params) }
                    "ui/message" -> host.runtime.scope.launch { handleSendMessage(id, params) }
                    "ui/download-file" -> host.runtime.scope.launch { handleDownloadFile(id, params) }
                    else -> if (id != null) replyError(id, -32601, "Method not supported: $method")
                }
            }

            private suspend fun handleLegacyOp(op: String, raw: JSONObject, id: Any?) {
                when (op) {
                    "call_tool" -> handleToolsCall(id, raw)
                    "read_resource" -> handleResourcesRead(id, raw)
                    "update_model_context" -> handleUpdateModelContext(id, raw)
                    "tool_info" -> {
                        val name = raw.optString("name").trim()
                        if (name.isEmpty()) return replyError(id, -32602, "Missing tool name.")
                        when (val res = sendMcpAppRpc(JSONObject().put("op", "tool_info").put("name", name))) {
                            is HostCallResult.Failure -> replyError(id, -32000, res.error.message ?: "tool_info failed")
                            is HostCallResult.Success -> replyResult(id, res.value.unwrapPayload("mcpToolInfo"))
                        }
                    }
                    else -> replyError(id, -32601, "Unsupported op: $op")
                }
            }

            private suspend fun handleToolsCall(id: Any?, params: JSONObject) {
                val toolName = params.optString("name").trim()
                if (toolName.isEmpty()) return replyError(id, -32602, "Tool name is required.")
                val args = params.optJSONObject("arguments") ?: JSONObject()

                // Mandatory security gate: inspect tool_info before executing call_tool.
                val infoRes = sendMcpAppRpc(JSONObject().put("op", "tool_info").put("name", toolName))
                if (infoRes is HostCallResult.Failure) {
                    return replyError(id, -32000, infoRes.error.message ?: "Could not verify tool permissions.")
                }
                val infoObj = (infoRes as HostCallResult.Success).value.unwrapPayload("mcpToolInfo")
                if (!infoObj.optBoolean("callable", false)) {
                    return replyError(id, -32601, "Tool '$toolName' is not callable from this app.")
                }
                if (!infoObj.optBoolean("readOnly", false)) {
                    val toolTitle = infoObj.optNonNullString("title").takeIf { it.isNotBlank() } ?: toolName
                    val formattedArgs = if (args.length() == 0) "{}" else runCatching { args.toString(2) }.getOrDefault(args.toString())
                    if (!bridge.confirm("Allow $serverName to run $toolTitle?", formattedArgs, "Allow") || closed) {
                        return replyError(id, -32000, "User declined tool call.")
                    }
                }
                val callBody = JSONObject().put("op", "call_tool").put("name", toolName).put("arguments", args)
                when (val callRes = sendMcpAppRpc(callBody)) {
                    is HostCallResult.Failure -> replyError(id, -32000, callRes.error.message ?: "Tool call failed.")
                    is HostCallResult.Success -> replyResult(id, callRes.value.unwrapPayload("mcpCallTool"))
                }
            }

            private suspend fun handleResourcesRead(id: Any?, params: JSONObject) {
                val uri = params.optString("uri").trim()
                if (uri.isEmpty()) return replyError(id, -32602, "Resource URI is required.")
                when (val res = sendMcpAppRpc(JSONObject().put("op", "read_resource").put("uri", uri))) {
                    is HostCallResult.Failure -> replyError(id, -32000, res.error.message ?: "Resource read failed.")
                    is HostCallResult.Success -> replyResult(id, res.value.unwrapPayload("mcpReadResource"))
                }
            }

            private suspend fun handleUpdateModelContext(id: Any?, params: JSONObject) {
                // Security: unconditionally pin conversationThreadId to the host-validated thread.
                val body = JSONObject().put("op", "update_model_context").put("conversationThreadId", rawConvTid).apply {
                    params.optJSONArray("content")?.let { put("content", it) }
                    params.optJSONObject("structuredContent")?.let { put("structuredContent", it) }
                }
                when (val res = sendMcpAppRpc(body)) {
                    is HostCallResult.Failure -> replyError(id, -32000, res.error.message ?: "Could not update context.")
                    is HostCallResult.Success -> replyResult(id, JSONObject())
                }
            }

            private suspend fun handleOpenLink(id: Any?, params: JSONObject) {
                val url = params.optString("url").trim()
                if (!isAllowedMcpAppExternalUrl(url)) return replyError(id, -32602, "Invalid link URL.")
                if (!bridge.confirm("Open link from $serverName?", url, "Open") || closed) {
                    return replyError(id, -32000, "User declined opening link.")
                }
                if (bridge.openLink(url)) replyResult(id, JSONObject()) else replyError(id, -32000, "Could not open link.")
            }

            private suspend fun handleSendMessage(id: Any?, params: JSONObject) {
                val text = extractMcpMessageText(params)
                if (text.isBlank()) return replyError(id, -32602, "Message content is empty.")
                if (!bridge.confirm("Send message from $serverName?", text, "Send") || closed) {
                    return replyError(id, -32000, "User declined sending message.")
                }
                val sendParams = JSONObject().put("threadId", rawConvTid).put("text", text).put("mode", "followup").withRemoteMachine(convRoute)
                when (val res = host.directRpc(convRoute.transportEnvironmentId, LiveGoatCoreClient.METHOD_SEND_INPUT, sendParams)) {
                    is HostCallResult.Failure -> replyError(id, -32000, res.error.message ?: "Could not send message.")
                    is HostCallResult.Success -> replyResult(id, JSONObject())
                }
            }

            private suspend fun handleDownloadFile(id: Any?, params: JSONObject) {
                val contents = params.optJSONArray("contents")
                if (contents == null || contents.length() == 0) return replyError(id, -32602, "No file contents provided.")
                val decodedFiles = mutableListOf<Triple<String, String, ByteArray>>()
                var totalBytes = 0L

                fun appendContentObject(obj: JSONObject, fallbackIndex: Int, fallbackName: String? = null): Boolean {
                    val rawName = obj.optNonNullString("uri").substringAfterLast('/')
                        .ifBlank { obj.optNonNullString("name").ifBlank { fallbackName ?: "download-$fallbackIndex" } }
                    val mime = obj.optNonNullString("mimeType").ifBlank { "application/octet-stream" }
                    val blob = obj.optNonNullString("blob")
                    val text = obj.optNonNullString("text")
                    val bytes = when {
                        blob.isNotEmpty() -> runCatching { Base64.decode(blob, Base64.DEFAULT) }.getOrNull()
                        text.isNotEmpty() -> text.toByteArray(Charsets.UTF_8)
                        else -> null
                    } ?: return true
                    totalBytes += bytes.size.toLong()
                    if (totalBytes > MCP_APP_MAX_DOWNLOAD_BYTES) return false
                    decodedFiles.add(Triple(rawName, mime, bytes))
                    return true
                }

                for (i in 0 until contents.length()) {
                    val item = contents.optJSONObject(i) ?: continue
                    val fallbackName = item.optNonNullString("name").ifBlank { null }
                    val embeddedResource = item.optJSONObject("resource")
                    if (embeddedResource != null) {
                        if (!appendContentObject(embeddedResource, i + 1, fallbackName)) return replyError(id, -32602, "Download exceeds 25 MB limit.")
                        continue
                    }
                    if (item.optNonNullString("type").lowercase(Locale.US) == "resource_link") {
                        val uri = item.optNonNullString("uri").trim()
                        if (uri.isEmpty()) continue
                        val readRes = sendMcpAppRpc(JSONObject().put("op", "read_resource").put("uri", uri))
                        if (readRes is HostCallResult.Failure) return replyError(id, -32000, readRes.error.message ?: "Could not read linked resource.")
                        val resolvedContents = (readRes as HostCallResult.Success).value.unwrapPayload("mcpReadResource").optJSONArray("contents") ?: continue
                        for (j in 0 until resolvedContents.length()) {
                            val resolvedObj = resolvedContents.optJSONObject(j) ?: continue
                            if (!appendContentObject(resolvedObj, i + 1, fallbackName)) return replyError(id, -32602, "Download exceeds 25 MB limit.")
                        }
                        continue
                    }
                    if (!appendContentObject(item, i + 1)) return replyError(id, -32602, "Download exceeds 25 MB limit.")
                }
                if (decodedFiles.isEmpty()) return replyError(id, -32602, "No valid file content to save.")
                if (!bridge.confirm("Save file from $serverName?", decodedFiles.joinToString(", ") { it.first }, "Save") || closed) {
                    return replyError(id, -32000, "User declined file save.")
                }
                val allOk = decodedFiles.fold(true) { ok, (name, mime, bytes) -> bridge.shareFile(name, mime, bytes) && ok }
                if (allOk) replyResult(id, JSONObject()) else replyError(id, -32000, "Could not save file.")
            }

            private suspend fun sendMcpAppRpc(requestBody: JSONObject): HostCallResult<JSONObject> =
                host.directRpc(
                    route.transportEnvironmentId,
                    "mcp_app_request",
                    JSONObject().put("threadId", route.rawThreadId).putItem(route.rawThreadId, itemId).put("request", requestBody).withRemoteMachine(route),
                )

            override fun close() {
                closed = true
            }
        }
        return HostCallResult.Success(session)
    }

    private fun JSONObject.withRemoteMachine(route: RichMediaRoute): JSONObject = apply {
        route.remoteMachine?.let { (nodeId, name) -> put("machine", JSONObject().put("nodeId", nodeId).put("name", name)) }
    }

    private fun parseMcpAppItemMeta(root: JSONObject): McpAppItemMeta? {
        val item = root.optJSONObject("turnItem") ?: root.optJSONObject("value")?.optJSONObject("turnItem") ?: root.optJSONObject("item") ?: root
        val body = item.optJSONObject("body") ?: item
        val outputMeta = body.optJSONObject("outputMeta") ?: item.optJSONObject("outputMeta")
        val output = body.optJSONObject("output") ?: item.optJSONObject("output")
        val appObj = outputMeta?.optJSONObject("goatMcpApp") ?: outputMeta?.optJSONObject("t3McpApp")
            ?: output?.optJSONObject("goatMcpApp") ?: output?.optJSONObject("t3McpApp")
            ?: body.optJSONObject("goatMcpApp") ?: body.optJSONObject("t3McpApp")
            ?: item.optJSONObject("goatMcpApp") ?: item.optJSONObject("t3McpApp")
            ?: outputMeta?.optJSONObject("inlineApp") ?: outputMeta?.optJSONObject("app")
            ?: body.optJSONObject("inlineApp") ?: body.optJSONObject("mcpApp")
            ?: item.optJSONObject("inlineApp") ?: item.optJSONObject("mcpApp")
            ?: return null
        val server = appObj.optNonNullString("server").ifBlank { appObj.optNonNullString("serverName") }.ifBlank { appObj.optNonNullString("title") }.takeIf { it.isNotBlank() }
        val attachmentId = appObj.optNonNullString("attachmentId").ifBlank { appObj.optNonNullString("htmlAttachmentId") }.ifBlank { body.optNonNullString("attachmentId") }.takeIf { it.isNotBlank() }
        val allow = buildMcpAppAllowAttribute(appObj.optJSONObject("permissions")).ifBlank { appObj.optNonNullString("allow") }.takeIf { it.isNotBlank() }
        val domainsArr = appObj.optJSONObject("csp")?.optJSONArray("frameDomains") ?: appObj.optJSONArray("frameDomains") ?: JSONArray()
        val domains = buildList(domainsArr.length()) {
            for (i in 0 until domainsArr.length()) domainsArr.optString(i).trim().takeIf { it.isNotEmpty() }?.let(::add)
        }
        val toolArguments = body.optJSONObject("input") ?: item.optJSONObject("input") ?: JSONObject()
        val rawResult = output?.optJSONObject("result") ?: output?.takeIf { it.has("content") || it.has("structuredContent") || it.has("isError") }
        return McpAppItemMeta(server, attachmentId, allow, domains, toolArguments, rawResult?.let(::normalizeMcpAppToolResult))
    }

    private fun buildMcpAppAllowAttribute(permissions: JSONObject?): String {
        if (permissions == null) return ""
        fun granted(key: String): Boolean = permissions.optJSONObject(key) != null || permissions.optBoolean(key, false)
        return buildList(4) {
            if (granted("camera")) add("camera")
            if (granted("microphone")) add("microphone")
            if (granted("geolocation")) add("geolocation")
            if (granted("clipboardWrite")) add("clipboard-write")
        }.joinToString("; ")
    }

    private fun normalizeMcpAppToolResult(raw: JSONObject): JSONObject = JSONObject().apply {
        put("content", raw.optJSONArray("content") ?: JSONArray())
        raw.optJSONObject("structuredContent")?.let { put("structuredContent", it) }
        if (raw.has("isError") && !raw.isNull("isError")) put("isError", raw.optBoolean("isError", false))
    }

    private fun serializeHostContext(ctx: McpAppHostContext): JSONObject = JSONObject()
        .put("displayMode", ctx.displayMode.wire)
        .put("availableDisplayModes", JSONArray(ctx.availableDisplayModes.map { it.wire }))
        .put(
            "containerDimensions",
            JSONObject().put("width", ctx.containerWidth).apply {
                ctx.containerHeight?.let { put("height", it) }
                ctx.containerMaxHeight?.let { put("maxHeight", it) }
            },
        )
        .put("theme", ctx.theme)
        .put("styles", JSONObject().put("variables", JSONObject().apply { ctx.styleVariables.forEach { (k, v) -> put(k, v) } }))
        .put("locale", ctx.locale)
        .put("timeZone", ctx.timeZone)
        .put("userAgent", ctx.userAgent)
        .put("platform", ctx.platform)
        .put("deviceCapabilities", JSONObject().put("touch", ctx.touch).put("hover", ctx.hover))

    private fun extractMcpMessageText(params: JSONObject): String {
        val direct = params.optNonNullString("text").trim()
        if (direct.isNotEmpty()) return direct
        val content = params.optJSONArray("content") ?: return ""
        return buildList(content.length()) {
            for (i in 0 until content.length()) {
                val block = content.optJSONObject(i) ?: continue
                if (block.optString("type") == "text") block.optNonNullString("text").trim().takeIf { it.isNotEmpty() }?.let(::add)
            }
        }.joinToString("\n")
    }

    companion object {
        private const val DEFAULT_MCP_LOOPBACK_TTL_MS: Long = 5L * 60L * 1000L
    }
}

/** The item as the computer knows it, which only takes an item id here. */
private fun JSONObject.putItem(rawThreadId: String, rowId: String): JSONObject = put("itemId", ThreadItemIds.source(rawThreadId, rowId)?.itemId ?: rowId)
