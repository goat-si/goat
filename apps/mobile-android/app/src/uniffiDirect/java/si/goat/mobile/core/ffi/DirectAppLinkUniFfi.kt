package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiCorePlatformException
import expo.modules.goatpenrs.core.FfiDeepLinkPrompt
import expo.modules.goatpenrs.core.readAppLink
import java.nio.charset.CharacterCodingException

/** links/app_link.rs through the generated bindings. */
internal object DirectAppLinkUniFfi {
    /** Null for a link that must not open. */
    fun read(rawUrl: String): RustAppLink? =
        try {
            readAppLink(rawUrl).run { RustAppLink(path, query, address, (prompt as? FfiDeepLinkPrompt.Text)?.text) }
        } catch (_: LinkageError) {
            null
        } catch (_: FfiCorePlatformException) {
            null
        } catch (_: CharacterCodingException) {
            null
        }
}
