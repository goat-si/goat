package ai.trygoat.bridge.access

/**
 * Apps a host may not read or control: banking, payment, password and sign-in apps, and Android settings and app stores, where a
 * host could give itself more access. The person can allow one of these on the phone, or protect any other app. This app itself
 * and the screens that grant permissions or install apps always stay blocked.
 */
class SensitivePackageGuard(
    private val ownPackage: String,
    private val protectedByPerson: () -> Set<String> = { emptySet() },
    private val allowedByPerson: () -> Set<String>,
) {
    fun isBlocked(packageName: String): Boolean = isAlwaysBlocked(packageName) || packageName in protectedByPerson() ||
        (isSensitive(packageName) && packageName !in allowedByPerson())

    fun isAlwaysBlocked(packageName: String): Boolean = packageName == ownPackage || packageName in PERMISSION_SCREENS

    fun isSensitive(packageName: String): Boolean {
        if (packageName in KNOWN) return true
        return packageName.lowercase().split('.', '_', '-').any { part ->
            part in WHOLE_PARTS || PART_ENDINGS.any(part::endsWith) || PART_CONTENTS.any(part::contains)
        }
    }

    companion object {
        private const val GOOGLE_SERVICES = "com.google.android.gms"

        /** Protected apps without a launcher entry. The settings screen has to look for them by name. */
        val WITHOUT_LAUNCHER = listOf(GOOGLE_SERVICES, "com.google.android.settings.intelligence")

        private val PERMISSION_SCREENS = setOf(
            "com.android.permissioncontroller",
            "com.google.android.permissioncontroller",
            "com.android.packageinstaller",
            "com.google.android.packageinstaller",
            "com.samsung.android.permissioncontroller",
            "com.samsung.android.packageinstaller",
            "com.miui.packageinstaller",
            "com.miui.securitycenter",
            "com.coloros.safecenter",
            "com.oplus.safecenter",
            "com.huawei.systemmanager",
            "com.vivo.permissionmanager",
            "com.iqoo.secure",
        )
        private val WHOLE_PARTS = setOf("otp", "totp", "passwords", "passkey", "stock", "securities", "finance", "wallet", "vault", "pass")
        private val PART_ENDINGS = listOf("bank", "banking", "pay", "wallet")
        private val PART_CONTENTS = listOf("authenticator", "passwordmanager", "keepass", "creditcard", "bitcoin", "crypto", "mobilebank", "smartbank", "samsungpass", "freeotp")
        private val KNOWN = setOf(
            // Google account prompts, security codes and saved passwords
            GOOGLE_SERVICES,
            // Android settings and app stores
            "com.android.settings",
            "com.google.android.settings.intelligence",
            "com.samsung.android.settings.intelligence",
            "com.android.vending",
            "com.sec.android.app.samsungapps",
            "com.skt.skaf.A000Z00040",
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
            "com.nordpass.android.app.password.manager",
            "com.callpod.android_apps.keeper",
            "com.beemdevelopment.aegis",
            "com.twofasapp",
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
            "com.naverfin.payapp",
            "com.kakaopay.app",
            "com.kbcard.cxh.appcard",
            "com.kbcard.kbkookmincard",
            "com.shcard.smartpay",
            "com.hyundaicard.appcard",
        )
    }
}

