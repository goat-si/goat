package ai.trygoat.bridge.ui

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.annotation.StringRes
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.lifecycleScope
import ai.trygoat.bridge.BridgeApplication
import ai.trygoat.bridge.R
import ai.trygoat.bridge.files.OfferedFile
import ai.trygoat.bridge.files.SharedContent
import ai.trygoat.bridge.files.ShareRefusal
import ai.trygoat.bridge.files.ShareRefused
import ai.trygoat.bridge.security.WindowHardening
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** The share target. Other apps can open it, so a file is copied only after the person agreed here. */
class ShareActivity : ComponentActivity() {
    private val runtime get() = (application as BridgeApplication).runtime
    private val content by lazy { SharedContent(this) }
    private var offered: List<OfferedFile> = emptyList()
    private var confirmedFor = 0
    private var shown by mutableStateOf(ShareUiState(emptyList()))

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        WindowHardening.apply(this)
        // The pairing the person sees now is the one they agree to.
        confirmedFor = runtime.inbox.pairing
        offered = content.offered(intent)
        shown = when {
            !runtime.isReadyToConnect -> ShareUiState(emptyList(), message = R.string.share_not_paired)
            offered.isEmpty() -> ShareUiState(emptyList(), message = R.string.share_nothing)
            else -> ShareUiState(offered.map { it.name })
        }
        setContent { BridgeTheme { ShareScreen(shown, onSend = ::send, onClose = ::finish) } }
    }

    override fun onResume() {
        super.onResume()
        runtime.isScreenVisible = true
    }

    override fun onPause() {
        runtime.isScreenVisible = false
        super.onPause()
    }

    private fun send() {
        if (shown.copying || shown.message != null) return
        shown = shown.copy(copying = true)
        lifecycleScope.launch {
            val refusal = withContext(Dispatchers.IO) { copyAll() }
            shown = shown.copy(copying = false, message = refusal?.let(::textOf) ?: R.string.share_done)
        }
    }

    /** Everything or nothing, so the person does not have to find out which files are missing. */
    private fun copyAll(): ShareRefusal? {
        val added = ArrayList<String>()
        try {
            for (file in offered) added += content.open(file).use { runtime.inbox.add(file.name, it, confirmedFor) }.id
            return null
        } catch (error: ShareRefused) {
            for (id in added) runCatching { runtime.inbox.remove(id) }
            return error.reason
        }
    }

    @StringRes
    private fun textOf(refusal: ShareRefusal): Int = when (refusal) {
        ShareRefusal.TOO_LARGE -> R.string.share_too_large
        ShareRefusal.FULL -> R.string.share_full
        ShareRefusal.UNREADABLE -> R.string.share_unreadable
        ShareRefusal.OTHER_COMPUTER -> R.string.share_not_paired
    }
}
