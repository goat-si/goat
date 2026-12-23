package ai.trygoat.bridge.access

/**
 * Apps a host may not read or control: banking, payment, password and sign-in apps. The person can allow one of them on the
 * phone. This app itself and the screens that grant permissions or install apps always stay blocked, because a host could use
 * them to give itself more access.
 */
class SensitivePackageGuard(private val ownPackage: String, private val allowedByPerson: () -> Set<String>) {
    fun isBlocked(packageName: String): Boolean =
        isAlwaysBlocked(packageName) || (isSensitive(packageName) && packageName !in allowedByPerson())

    fun isAlwaysBlocked(packageName: String): Boolean = packageName == ownPackage || packageName in PERMISSION_SCREENS

    fun isSensitive(packageName: String): Boolean {
        if (packageName in KNOWN) return true
        return packageName.lowercase().split('.', '_', '-').any { part ->
            part in WHOLE_PARTS || PART_ENDINGS.any(part::endsWith) || PART_CONTENTS.any(part::contains)
        }
    }

    private companion object {
        val PERMISSION_SCREENS = setOf(
            "com.android.permissioncontroller",
            "com.google.android.permissioncontroller",
            "com.android.packageinstaller",
            "com.google.android.packageinstaller",
            "com.samsung.android.permissioncontroller",
        )
        val WHOLE_PARTS = setOf("otp", "totp", "passwords", "passkey", "stock", "securities", "finance", "wallet", "vault", "pass")
        val PART_ENDINGS = listOf("bank", "banking", "pay", "wallet")
        val PART_CONTENTS = listOf("authenticator", "passwordmanager", "keepass", "creditcard", "bitcoin", "crypto", "mobilebank", "smartbank")
        val KNOWN = setOf(
            // Sign-in and passwords
            "com.azure.authenticator",
            "com.authy.authy",
            "com.okta.android.auth",
            "com.duosecurity.duomobile",
            "com.x8bit.bitwarden",
            "com.agilebits.onepassword",
            "com.onepassword.android",
            "com.lastpass.lpandroid",
            "com.dashlane",
            "proton.android.pass",
            // Payment and money
            "com.google.android.apps.walletnfcrel",
            "com.google.android.apps.nbu.paisa.user",
            "com.paypal.android.p2pmobile",
            "com.venmo",
            "com.squareup.cash",
            "com.revolut.revolut",
            "com.transferwise.android",
            "com.coinbase.android",
            "com.binance.dev",
            "com.robinhood.android",
            "com.chase.sig.android",
            "com.wf.wellsfargomobile",
            "com.infonow.bofa",
            "com.konylabs.capitalone",
            "com.americanexpress.android.acctsvcs.us",
            // Korea
            "viva.republica.toss",
            "com.kakaobank.channel",
            "com.kbstar.kbbank",
            "com.shinhan.sbanking",
            "com.wooribank.smart.npib",
            "com.kebhana.hanapush",
            "nh.smart.banking",
            "com.ibk.android.ionebank",
            "com.dunamu.exchange",
            "com.btckorea.bithumb",
            "com.sktelecom.tauth",
            "com.kt.ktauth",
            "com.lguplus.smartotp",
            "kr.go.mobileid",
        )
    }
}

