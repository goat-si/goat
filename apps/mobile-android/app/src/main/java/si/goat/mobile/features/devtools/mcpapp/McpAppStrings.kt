package si.goat.mobile.features.devtools.mcpapp

import android.content.res.Resources
import si.goat.mobile.R

/**
 * Localized copy provider for non-composable MCP app prompt builders and state helpers.
 * Production code uses [ResourcesMcpAppStrings]; tests can supply Robolectric resources or a fake.
 */
interface McpAppStrings {
    fun defaultTitle(): String
    fun unavailable(): String
    fun exitFullscreen(): String
    fun showApp(): String
    fun cancel(): String
    fun open(): String
    fun send(): String
    fun save(): String
    fun allow(): String
    fun unableToLoad(server: String): String
    fun closed(server: String): String
    fun openFullscreen(server: String): String
    fun restoreA11y(server: String): String
    fun restoreHint(): String
    fun navigatedAway(server: String): String
    fun webViewLabel(server: String): String
    fun confirmOpenLinkTitle(server: String): String
    fun confirmSendMessageTitle(server: String): String
    fun confirmSaveFileTitle(server: String): String
    fun confirmCallToolTitle(server: String, tool: String): String
}

class ResourcesMcpAppStrings(private val res: Resources) : McpAppStrings {
    override fun defaultTitle(): String = res.getString(R.string.mcp_app_default_title)
    override fun unavailable(): String = res.getString(R.string.mcp_app_unavailable)
    override fun exitFullscreen(): String = res.getString(R.string.mcp_app_exit_fullscreen)
    override fun showApp(): String = res.getString(R.string.mcp_app_show_app)
    override fun cancel(): String = res.getString(R.string.action_cancel)
    override fun open(): String = res.getString(R.string.action_open)
    override fun send(): String = res.getString(R.string.action_send)
    override fun save(): String = res.getString(R.string.action_save)
    override fun allow(): String = res.getString(R.string.mcp_app_confirm_allow)
    override fun unableToLoad(server: String): String =
        res.getString(R.string.mcp_app_unable_to_load, server)

    override fun closed(server: String): String =
        res.getString(R.string.mcp_app_closed, server)

    override fun openFullscreen(server: String): String =
        res.getString(R.string.mcp_app_open_fullscreen, server)

    override fun restoreA11y(server: String): String =
        res.getString(R.string.mcp_app_restore_a11y, server)

    override fun restoreHint(): String = res.getString(R.string.mcp_app_restore_hint)

    override fun navigatedAway(server: String): String =
        res.getString(R.string.mcp_app_navigated_away, server)

    override fun webViewLabel(server: String): String =
        res.getString(R.string.mcp_app_webview_label, server)

    override fun confirmOpenLinkTitle(server: String): String =
        res.getString(R.string.mcp_app_confirm_open_link_title, server)

    override fun confirmSendMessageTitle(server: String): String =
        res.getString(R.string.mcp_app_confirm_send_message_title, server)

    override fun confirmSaveFileTitle(server: String): String =
        res.getString(R.string.mcp_app_confirm_save_file_title, server)

    override fun confirmCallToolTitle(server: String, tool: String): String =
        res.getString(R.string.mcp_app_confirm_call_tool_title, server, tool)
}
