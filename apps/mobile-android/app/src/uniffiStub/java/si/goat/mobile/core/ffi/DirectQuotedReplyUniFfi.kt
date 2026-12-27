package si.goat.mobile.core.ffi

import java.util.ServiceLoader

/**
 * For builds without the generated bindings (`expo.modules.goatpenrs.core.*`). Nothing connects to a computer there, so only the JVM
 * tests need the quote rules, and they bring a [QuotedReplyCore] of their own.
 */
internal object DirectQuotedReplyUniFfi : QuotedReplyCore by (
    ServiceLoader.load(QuotedReplyCore::class.java, QuotedReplyCore::class.java.classLoader).firstOrNull()
        ?: error("This build has no shared quote rules.")
)
