package si.goat.mobile.core

import kotlinx.coroutines.CancellationException
import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.storage.HostStorageFailure
import si.goat.mobile.core.storage.saveHostValue

class LiveHostStorageTest {
    private class Store(private val error: Exception?) : SecureSecretStore {
        override fun getString(key: String): String? = null
        override fun putString(key: String, value: String): Boolean = error?.let { throw it } ?: false
        override fun remove(key: String) = false
        override fun contains(key: String) = false
    }

    @Test fun falseAndThrowingWritesExposeNoStoreDetail() {
        for (problem in listOf(null, IllegalStateException("private-detail"))) {
            val failure = assertThrows(HostStorageFailure::class.java) {
                Store(problem).saveHostValue("selected", "a")
            }
            assertNull(failure.cause)
            assertFalse(failure.message.orEmpty().contains("private-detail"))
        }
    }

    @Test fun cancellationIsRethrownUnchanged() {
        val cancelled = CancellationException()
        assertSame(cancelled, assertThrows(CancellationException::class.java) {
            Store(cancelled).saveHostValue("selected", "a")
        })
    }
}
