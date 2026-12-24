// The 1Password accounts of the demo host (secret_providers), with the answers goat2-host gives.
import type { OnePasswordAccount, SecretProvidersReply, SecretProvidersRequest, SecretProviderUse } from "@goat2/contracts-rs";

export type OnePasswordAnswer = { readonly reply: SecretProvidersReply } | { readonly reason: string; readonly message: string };

export class FakeOnePassword {
  private edits = 0;
  private accounts: readonly OnePasswordAccount[];
  private readonly uses: Readonly<Record<string, readonly SecretProviderUse[]>>;
  private readonly testResult: string;
  constructor(
    accounts: readonly OnePasswordAccount[],
    uses: Readonly<Record<string, readonly SecretProviderUse[]>> = {},
    testResult = "ok",
  ) {
    this.accounts = accounts;
    this.uses = uses;
    this.testResult = testResult;
  }

  /** Somebody edited the list elsewhere. */
  editElsewhere(accounts: readonly OnePasswordAccount[]) {
    this.accounts = accounts;
    this.edits += 1;
  }

  answer(request: SecretProvidersRequest): OnePasswordAnswer {
    if ((request.op === "set" || request.op === "remove") && request.revision !== String(this.edits)) {
      return { reason: "accounts_changed", message: "The accounts changed in the meantime." };
    }
    if (request.op === "list") return { reply: this.reply() };
    if (request.op === "set") {
      const { account } = request;
      const others = this.accounts.filter((item) => item.id !== account.id);
      this.editElsewhere([...others, account].sort((a, b) => a.id.localeCompare(b.id)));
      return { reply: this.reply() };
    }
    if (!this.accounts.some((item) => item.id === request.id)) {
      return { reason: "account_not_found", message: "No 1Password account has this name." };
    }
    const uses = [...(this.uses[request.id] ?? [])];
    if (request.op === "test") return { reply: { ...this.reply(), test: this.testResult } };
    if (request.op === "where_used" || (uses.length > 0 && !request.inUseConfirmed)) return { reply: { ...this.reply(), uses } };
    this.editElsewhere(this.accounts.filter((item) => item.id !== request.id));
    return { reply: this.reply() };
  }

  private reply(): SecretProvidersReply {
    return { revision: String(this.edits), accounts: [...this.accounts] };
  }
}
