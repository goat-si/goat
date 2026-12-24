// Lazy English catalog group "providers" (P14-4b, ../coreCatalog.ts): the account, sign-in, install and details strings of
// Settings > Providers, the model picker's account switcher and the rate-limit bar. The model chip's own strings stay in core.
// Importing this module registers them for t(); catalogGroups.test.ts proves every module that names one of these keys
// loads only after it.
import { registerWebStrings } from "../index.ts";
import ns_providers_account from "../translations/en/providers.account.json";
import ns_providers_addAccount from "../translations/en/providers.addAccount.json";
import ns_providers_policy from "../translations/en/providers.policy.json";
import ns_providers_health from "../translations/en/providers.health.json";
import ns_providers_limit from "../translations/en/providers.limit.json";
import ns_providers_details from "../translations/en/providers.details.json";
import ns_providers_auth from "../translations/en/providers.auth.json";
import ns_providers_grokDualAuth from "../translations/en/providers.grokDualAuth.json";
import ns_providers_install from "../translations/en/providers.install.json";
import ns_providers_firstRun from "../translations/en/providers.firstRun.json";
import ns_providers_sidebar from "../translations/en/providers.sidebar.json";
import ns_providers_models from "../translations/en/providers.models.json";
import ns_providers_repair from "../translations/en/providers.repair.json";

registerWebStrings({ ...ns_providers_grokDualAuth, ...ns_providers_install, ...ns_providers_firstRun, ...ns_providers_sidebar, ...ns_providers_models, ...ns_providers_repair, ...ns_providers_account, ...ns_providers_addAccount, ...ns_providers_policy, ...ns_providers_health, ...ns_providers_limit, ...ns_providers_details, ...ns_providers_auth });
