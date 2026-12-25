package si.goat.mobile.core.auth

import org.junit.Assert.assertThrows
import org.junit.Test

class UnavailableCloudAuthTest {
    @Test
    fun openFailsWithSecretStoreError() {
        assertThrows(FfiCloudAuthException.SecretStoreFailed::class.java) { UnavailableCloudAuth.open() }
    }
}
