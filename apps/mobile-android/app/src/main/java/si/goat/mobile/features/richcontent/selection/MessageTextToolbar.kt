package si.goat.mobile.features.richcontent.selection

import android.view.ActionMode
import android.view.Menu
import android.view.MenuItem
import android.view.View
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.platform.TextToolbar
import androidx.compose.ui.platform.TextToolbarStatus
import si.goat.mobile.features.richcontent.RichContentSharing

internal data class MessageToolbarLabels(val quote: String, val menu: String, val share: String)

/** The system's floating toolbar over selected words, as Compose shows it, with Quote reply, the message's actions and Share. */
internal class MessageTextToolbar(private val view: View, private val clipboard: SelectionClipboard) : TextToolbar {
    var labels = MessageToolbarLabels("", "", "")
    var onQuote: ((String) -> Unit)? = null
    var onMenu: (() -> Unit)? = null

    private var mode: ActionMode? = null
    private var area = Rect.Zero
    private var onCopy: (() -> Unit)? = null
    private var onSelectAll: (() -> Unit)? = null

    override val status: TextToolbarStatus
        get() = if (mode != null) TextToolbarStatus.Shown else TextToolbarStatus.Hidden

    override fun showMenu(
        rect: Rect,
        onCopyRequested: (() -> Unit)?,
        onPasteRequested: (() -> Unit)?,
        onCutRequested: (() -> Unit)?,
        onSelectAllRequested: (() -> Unit)?,
    ) {
        area = rect
        onCopy = onCopyRequested
        onSelectAll = onSelectAllRequested
        // While the feed scrolls this comes with every frame, and the toolbar only moves.
        mode?.invalidate() ?: run { mode = view.startActionMode(callback, ActionMode.TYPE_FLOATING) }
    }

    override fun hide() {
        val shown = mode ?: return
        mode = null
        shown.finish()
    }

    private fun items(): List<Item> = Item.entries.filter { item ->
        when (item) {
            Item.COPY, Item.SHARE -> onCopy != null
            Item.QUOTE -> onCopy != null && onQuote != null
            Item.MENU -> onMenu != null
            Item.SELECT_ALL -> onSelectAll != null
        }
    }

    private val callback = object : ActionMode.Callback2() {
        override fun onCreateActionMode(mode: ActionMode, menu: Menu): Boolean {
            fill(menu)
            return menu.size() > 0
        }

        override fun onPrepareActionMode(mode: ActionMode, menu: Menu): Boolean {
            if ((0 until menu.size()).map { menu.getItem(it).itemId } == items().map { it.id }) return false
            fill(menu)
            return true
        }

        override fun onActionItemClicked(mode: ActionMode, item: MenuItem): Boolean {
            // Copying ends the selection, and that closes the toolbar.
            when (Item.entries.firstOrNull { it.id == item.itemId } ?: return false) {
                Item.COPY -> onCopy?.invoke()
                Item.QUOTE -> onCopy?.let(clipboard::take)?.let { onQuote?.invoke(it) }
                Item.MENU -> onMenu?.invoke()
                Item.SELECT_ALL -> {
                    onSelectAll?.invoke()
                    // Compose does not say that everything is selected now.
                    onSelectAll = null
                    mode.invalidate()
                }
                Item.SHARE -> onCopy?.let(clipboard::take)?.let { RichContentSharing.shareText(view.context, it) }
            }
            return true
        }

        override fun onDestroyActionMode(destroyed: ActionMode) {
            if (mode === destroyed) mode = null
        }

        override fun onGetContentRect(mode: ActionMode, view: View, outRect: android.graphics.Rect) =
            outRect.set(area.left.toInt(), area.top.toInt(), area.right.toInt(), area.bottom.toInt())
    }

    private fun fill(menu: Menu) {
        menu.clear()
        items().forEachIndexed { order, item ->
            val title = when (item) {
                Item.COPY -> view.resources.getString(android.R.string.copy)
                Item.QUOTE -> labels.quote
                Item.MENU -> labels.menu
                Item.SELECT_ALL -> view.resources.getString(android.R.string.selectAll)
                Item.SHARE -> labels.share
            }
            menu.add(Menu.NONE, item.id, order, title).setShowAsAction(MenuItem.SHOW_AS_ACTION_IF_ROOM)
        }
    }

    private enum class Item(val id: Int) { COPY(1), QUOTE(2), MENU(5), SELECT_ALL(3), SHARE(4) }
}
