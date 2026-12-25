package si.goat.mobile.core.ffi

import java.util.ServiceLoader

/**
 * For builds without the generated bindings (`expo.modules.goatpenrs.core.*`). Nothing connects to a computer there, so only the JVM tests
 * need the Inbox rules, and they bring an [InboxCore] of their own.
 */
internal object DirectInboxUniFfi : InboxCore by (
    ServiceLoader.load(InboxCore::class.java, InboxCore::class.java.classLoader).firstOrNull() ?: error("This build has no shared Inbox rules.")
)
