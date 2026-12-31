// What a guest page's preload and Electron main say to each other about a sign-in. The preload bundles this file on its
// own, so it imports nothing.
export const LOGIN_CAPTURE_CHANNEL = "preview:login-capture";
export const LOGIN_STATE_CHANNEL = "preview:login-state";
export const LOGIN_CONTROL_CHANNEL = "preview:login-control";

/** Attributes and label of a field, never its value. */
export interface LoginFieldHints {
  readonly type: string;
  readonly autocomplete: string;
  readonly name: string;
  readonly id: string;
  readonly label: string;
  readonly inputMode: string;
  readonly maxLength: number;
}

/** A submitted sign-in. The password is empty on a step that asks for the user name only. */
export interface LoginCapture {
  readonly token: string;
  readonly origin: string;
  readonly username: Uint8Array;
  readonly password: Uint8Array;
  readonly usernameField: LoginFieldHints | null;
  readonly passwordField: LoginFieldHints | null;
}

export interface LoginPageState {
  readonly request: number;
  readonly error: boolean;
  readonly loading: boolean;
  /** The visible fields. Every masked one has the type password, and main decides which of those is a one-time code. */
  readonly fields: ReadonlyArray<LoginFieldHints>;
}

export type LoginControl =
  | { readonly type: "arm"; readonly token: string }
  | { readonly type: "disarm" }
  | { readonly type: "probe"; readonly request: number };

const SIGN_IN = /(?:sign|log)[\s-]?(?:in|on)\b|\b(?:continue|next|submit)\b|로그인|계속|다음|登录|登入|继续|下一步|ログイン|続ける|次へ|anmelden|einloggen|weiter|connexion|connecter|continuer|suivant|iniciar sesi[oó]n|entrar|acceder|continuar|siguiente|avan[cç]ar|войти|далее/iu;
const LEAVE = /^\s*(?:[×✕✖x]\s*$|(?:close|cancel|dismiss|back|닫기|취소|뒤로|关闭|取消|閉じる|キャンセル|schließen|abbrechen|fermer|annuler|cerrar|cancelar|fechar|закрыть|отмена)(?!\p{L}))/iu;
const WRONG = /(?:incorrect|invalid|wrong|not (?:match|recogni[sz]ed)|doesn.t match|try again)|(?:일치하지|올바르지|잘못|틀렸|다시 (?:시도|확인))|(?:错误|不正确)|(?:正しくありません|間違|一致しません)|(?:falsch|ungültig|incorrecte?|invalide|incorrect[ao]|inválid[ao]|невер)/iu;
/** Shows the password or asks for help with it. No sign-in, even from a submit button. */
const HELP = /\b(?:forgot|show|hide|reveal|vergessen|anzeigen|afficher|mostrar)\b|찾기|잊|보기|표시|숨기|忘|显示|隐藏|表示|oubli|olvid|esquec|забыл|показать|\b(?:with|via|using|mit|avec|con|com) (?:google|apple|facebook|github|microsoft|kakao|naver|sso|a passkey)/iu;
/** Signs in with another account or as nobody. */
const OTHER_WAY = /\breset\b|\b(?:with|via|using|mit|avec|con|com)\b(?!.*(?:e-?mail|password))|google|facebook|github|kakao|naver|passkey|guest|재설정|카카오|네이버|구글|애플|패스키|게스트|비회원|重置|访客|游客|パスキー|ゲスト|\bgast\b|invité|invitado|convidado|гост/iu;
const USERNAME = /^(?:user|login|account|id|uid)$|(?:user|login|account|member)[\s_-]?(?:name|id)|identifier|loginfmt|아이디/iu;
const IGNORED = ["1p-ignore", "lpignore", "bwignore", "bro-ignore"].map((name) => "[data-" + name + ']:not([data-' + name + '="false"])').join();
const CONTROL = "button, input[type=submit], input[type=image], input[type=button], a[href], [role=button]";
const ALERTS = "[role=alert], [aria-live=assertive], [class*=error i], [id*=error i]";
const PRESS_COUNTS_MS = 10_000;
const MAX_TEXT = 256;
/** Main refuses more. */
const MAX_USERNAME = 1_024;
const MAX_PASSWORD = 4_096;
const FORGET_AFTER_MS = 10_000;
/** Enter, the click it makes and the submit are one sign-in. */
const ONE_SIGN_IN_MS = 500;

/** Fields that were masked once. A page that shows the password makes them text fields. */
const masked = new WeakSet<Element>();

const visible = (element: Element): boolean =>
  element.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && element.getClientRects().length > 0;
const isPassword = (field: HTMLInputElement): boolean => {
  const isMasked = masked.has(field) || field.type === "password" || /\b(?:current|new)-password\b/u.test(field.autocomplete) ||
    !/^(?:none)?$/u.test(getComputedStyle(field).getPropertyValue("-webkit-text-security"));
  if (isMasked) masked.add(field);
  return isMasked;
};
const isText = (field: HTMLInputElement): boolean => /^(?:text|email|tel|password)$/u.test(field.type);
const labelOf = (element: Element): string => {
  const labels = element instanceof HTMLInputElement ? [...(element.labels ?? [])].map((label) => label.textContent) : [element.textContent];
  const named = ["aria-label", "placeholder", "title", "value"].map((name) =>
    name === "value" && !element.matches("input[type=submit], input[type=button]") ? "" : element.getAttribute(name));
  return [...labels, ...named].join(" ").replace(/\s+/gu, " ").trim().slice(0, MAX_TEXT);
};
const cut = (text: string | null): string => (text ?? "").slice(0, MAX_TEXT);
const hintsOf = (field: HTMLInputElement): LoginFieldHints => ({
  type: isPassword(field) ? "password" : field.type, autocomplete: cut(field.getAttribute("autocomplete")), name: cut(field.name), id: cut(field.id),
  label: labelOf(field), inputMode: cut(field.inputMode), maxLength: field.maxLength,
});
/** A form hands out its fields by name, so an input called querySelectorAll would hide the method. */
const inputsIn = (scope: ParentNode): HTMLInputElement[] =>
  [...(scope instanceof HTMLFormElement ? HTMLFormElement.prototype.querySelectorAll.call(scope, "input") : scope.querySelectorAll("input"))]
    .filter((field): field is HTMLInputElement => field instanceof HTMLInputElement && isText(field));
const scopeOf = (element: Element): ParentNode =>
  (element as HTMLInputElement).form ?? element.closest("form, dialog, [role=dialog]") ?? (element.getRootNode() as ParentNode);
/** Of user[email] only the last part tells what the field is. */
const isNamed = (field: HTMLInputElement, pattern: RegExp): boolean =>
  [field.name.split(/[[\].]+/u).filter(Boolean).at(-1) ?? "", field.id].some((name) => pattern.test(name));
const isEmail = (field: HTMLInputElement): boolean =>
  /\bemail\b/u.test(field.autocomplete) || field.type === "email" || isNamed(field, /e-?mail(?![\s_-]?(?:domain|host|provider|code))|이메일/iu);
const namesUser = (field: HTMLInputElement): boolean =>
  /\busername\b/u.test(field.autocomplete) || isEmail(field) || isNamed(field, USERNAME);
/** Shadow roots end closest(), so the search goes on at the host. */
const isIgnored = (element: Element | null | undefined): boolean => {
  for (let at = element; at; at = (at.getRootNode() as Partial<ShadowRoot>).host) if (at.closest(IGNORED)) return true;
  return false;
};
const usernameFor = (scope: ParentNode, password: HTMLInputElement | null): HTMLInputElement | undefined => {
  const filled = inputsIn(scope).filter((field) => field.value !== "" && !isPassword(field));
  const before = filled.filter((field) => password && field.compareDocumentPosition(password) & Node.DOCUMENT_POSITION_FOLLOWING && visible(field));
  return filled.find((field) => /\busername\b/u.test(field.autocomplete)) ?? filled.find((field) => isEmail(field) && visible(field)) ??
    filled.find((field) => namesUser(field) && visible(field)) ?? before.at(-1);
};
/** A form that changes or repeats a password has several. The new one counts. */
const passwordIn = (scope: ParentNode): HTMLInputElement | undefined => {
  const filled = inputsIn(scope).filter((field) => field.value !== "" && isPassword(field) && visible(field));
  return filled.find((field, index) => filled.slice(index + 1).some((other) => other.value === field.value)) ??
    (filled.length > 1 ? filled.find((field) => /\bnew-password\b/u.test(field.autocomplete)) : undefined) ?? filled[0];
};
const SOLID = "img, svg, canvas, video, iframe, input, button";
type Root = Document | ShadowRoot;
/** An app may put its sign-in form into a shadow root of a new page, where nobody typed yet. A form with a field called shadowRoot has none. */
const openRoots = (root: Root): Root[] => [root, ...[...root.querySelectorAll("*")].flatMap(({ shadowRoot }) => (shadowRoot instanceof ShadowRoot ? openRoots(shadowRoot) : []))];
/** Whether the page shows anything. A closed shadow root shows nothing that can be read, so its page counts as not drawn. */
const isDrawn = (root: Root): boolean => [...(root === document && document.body ? [document.body] : []), ...[...root.querySelectorAll("*:not(svg *, script, style)")].slice(0, 5_000)].some((element) =>
  (element.matches(SOLID) || [...element.childNodes].some((node) => node.nodeType === Node.TEXT_NODE && node.textContent?.trim() !== "")) && visible(element));
const isSubmit = (element: Element | null): element is HTMLButtonElement | HTMLInputElement =>
  (element instanceof HTMLButtonElement || element instanceof HTMLInputElement) && element.form !== null && /^(?:submit|image)$/u.test(element.type);
/** "Continue as guest" beside a plain sign-in button of the same form. Alone, a name like "Sign in to GitHub" is the sign-in. */
const isOtherWay = (submitter: HTMLElement | null, form: HTMLFormElement): boolean => submitter !== null && OTHER_WAY.test(labelOf(submitter)) &&
  [...HTMLFormElement.prototype.querySelectorAll.call(form, "button, input")].some((other) => other !== submitter && isSubmit(other) && ![OTHER_WAY, HELP, LEAVE].some((name) => name.test(labelOf(other))));
/** Told apart by a number, so no text of the page is kept. */
const signOf = (text: string): number => [...text].reduce((sum, char) => (Math.imul(sum, 31) + (char.codePointAt(0) ?? 0)) | 0, 7);
const errorSigns = (roots: readonly ParentNode[], passwordVisible: boolean): number[] => roots.flatMap((root) => [
  ...inputsIn(root).filter((field) => field.ariaInvalid === "true" && visible(field)).map((field) => "field " + field.name + " " + field.id),
  ...[...root.querySelectorAll(ALERTS)].slice(0, 50).filter(visible).map((alert) => (alert.textContent ?? "").trim().slice(0, 300))
    .filter((message) => message !== "" && (passwordVisible || WRONG.test(message))),
].map(signOf));

interface CapturePorts {
  readonly ipc: {
    send(channel: string, message: LoginCapture | LoginPageState): void;
    on(channel: string, listener: (event: unknown, control: LoginControl) => void): unknown;
  };
  readonly isComposing: (event: KeyboardEvent) => boolean;
}

/** One sign-in at a time. It keeps the fields and never a value: they are read only at the moment of a capture. */
class SignInWatch {
  readonly #ports: CapturePorts;
  readonly #observer = new MutationObserver(() => this.#settleSoon());
  /** Held weakly: a removed sign-in box goes away with what was typed in it. */
  #shadows: ReadonlyArray<WeakRef<ShadowRoot>> = [];
  /** The password a person typed and that was not sent yet. */
  #attempt: { readonly field: HTMLInputElement; username: HTMLInputElement | undefined; pressedAt: number; answered: boolean; moved: boolean } | null = null;
  #token: string | null = null;
  #sentAt = -Infinity;
  #check: ReturnType<typeof setTimeout> | undefined;
  #forget: ReturnType<typeof setTimeout> | undefined;
  #signsBefore: ReadonlySet<number> = new Set();

  constructor(ports: CapturePorts) {
    this.#ports = ports;
  }

  arm(token: string | null): void {
    this.#token = token;
    if (token === null) this.#stop();
  }

  #roots(): Root[] {
    const live = this.#shadows.map((shadow) => shadow.deref()).filter((shadow) => shadow?.host.isConnected === true);
    return [document, ...live.filter((shadow) => shadow !== undefined)];
  }

  /** Also those nobody typed in. */
  #allRoots(): Root[] {
    return [...new Set([...openRoots(document), ...this.#roots()])];
  }

  stateFor(request: number): LoginPageState {
    const roots = this.#allRoots();
    const fields = roots.flatMap(inputsIn).filter(visible).slice(0, 101).map(hintsOf);
    const signs = errorSigns(roots, fields.some(({ type }) => type === "password"));
    // A page that has not drawn anything yet may still draw its sign-in form.
    return { request, error: signs.some((sign) => !this.#signsBefore.has(sign)), loading: document.readyState === "loading" || !roots.some(isDrawn), fields };
  }

  readonly onInput = (event: Event): void => {
    const field = event.composedPath()[0];
    if (!event.isTrusted || this.#token === null || !(field instanceof HTMLInputElement) || !isText(field)) return;
    const root = field.getRootNode();
    if (root instanceof ShadowRoot && !this.#roots().includes(root)) this.#shadows = [...this.#shadows, new WeakRef(root)];
    const attempt = this.#attempt;
    if (isPassword(field)) return this.#begin(field);
    if (!attempt || scopeOf(field) !== scopeOf(attempt.field)) return;
    attempt.pressedAt = -Infinity;
    attempt.username = usernameFor(scopeOf(field), attempt.field);
  };

  readonly onKeyDown = (event: KeyboardEvent): void => {
    const field = event.composedPath()[0];
    if (!event.isTrusted || event.repeat || this.#ports.isComposing(event)) return;
    if (event.key === "Escape") return this.#stop();
    if (event.key !== "Enter" || !(field instanceof HTMLInputElement) || !isText(field)) return;
    if (!isPassword(field) && !namesUser(field) && field !== usernameFor(scopeOf(field), this.#attempt?.field ?? null)) return;
    this.#submitted(scopeOf(field));
  };

  readonly onClick = (event: MouseEvent): void => {
    const path = event.composedPath().filter((node) => node instanceof HTMLElement);
    const control = path.find((node) => node.matches(CONTROL));
    if (!event.isTrusted) return;
    if (!control) return this.#pressed(path[0]);
    const label = labelOf(control);
    // A submit button named like this may still send the password. Then its form says so in onSubmit.
    if (HELP.test(label) || OTHER_WAY.test(label)) return this.#setAside();
    const signsIn = SIGN_IN.test(label);
    if (LEAVE.test(label) || (control.matches("a[href]") && !signsIn)) return this.#stop();
    const submits = isSubmit(control);
    if (submits || signsIn) return this.#submitted(this.#attempt && !submits ? scopeOf(this.#attempt.field) : scopeOf(control));
    this.#pressed(control);
  };

  readonly onSubmit = (event: Event): void => {
    const { submitter } = event as SubmitEvent;
    if (!event.isTrusted || !navigator.userActivation.isActive || (submitter && HELP.test(labelOf(submitter)))) return;
    if (event.target instanceof HTMLFormElement && !isOtherWay(submitter, event.target)) this.#submitted(event.target);
  };

  readonly onLeave = (): void => {
    if (this.#attempt && performance.now() - this.#attempt.pressedAt < PRESS_COUNTS_MS) this.#sendAttempt();
  };

  /** Some pages sign in from a button without a name, or from plain text. A click on the space around a box has no short text. */
  #pressed(target: HTMLElement | undefined): void {
    const text = target?.textContent?.trim() ?? "";
    if (!this.#attempt || !target) return;
    if (!target.matches(CONTROL)) {
      if (LEAVE.test(text)) return this.#stop();
      if (text === "" || text.length > 40 || HELP.test(text) || OTHER_WAY.test(text) || target.closest("label")) return;
    }
    Object.assign(this.#attempt, { pressedAt: performance.now(), answered: false, moved: false });
  }

  /** The password stays typed, but what happens next says nothing about it. */
  #setAside(): void {
    if (this.#attempt) this.#attempt.pressedAt = -Infinity;
  }

  /** pushState, replaceState and a changed hash. Going back or forward is no sign-in. */
  readonly onAddress = (event: Event & { readonly navigationType?: unknown }): void => {
    if (!this.#attempt || !/^(?:push|replace)$/u.test(String(event.navigationType))) return;
    this.#attempt.moved = true;
    this.#settleSoon();
  };

  onResponses(entries: readonly PerformanceResourceTiming[]): void {
    const attempt = this.#attempt;
    // The browser rounds both times.
    if (!attempt || !entries.some(({ initiatorType, startTime }) => /^(?:fetch|xmlhttprequest)$/u.test(initiatorType) && startTime >= attempt.pressedAt - 1)) return;
    attempt.answered = true;
    this.#settleSoon();
  }

  #begin(field: HTMLInputElement): void {
    this.#stop();
    masked.add(field);
    this.#attempt = { field, username: usernameFor(scopeOf(field), field), pressedAt: -Infinity, answered: false, moved: false };
    for (const root of this.#roots()) {
      this.#observer.observe(root, { subtree: true, childList: true, attributes: true, attributeFilter: ["class", "style", "hidden", "open", "aria-hidden"] });
    }
  }

  #stop(): void {
    this.#attempt = null;
    this.#observer.disconnect();
    clearTimeout(this.#check);
    clearTimeout(this.#forget);
    this.#check = this.#forget = undefined;
  }

  #send(username: HTMLInputElement | undefined, password: HTMLInputElement | null): void {
    if (this.#token === null || [username, password].some(isIgnored)) return this.#stop();
    if ((username?.value.length ?? 0) > MAX_USERNAME || (password?.value.length ?? 0) > MAX_PASSWORD) return this.#stop();
    this.#signsBefore = new Set(errorSigns(this.#allRoots(), true));
    const encoder = new TextEncoder();
    const secret = { username: encoder.encode(username?.value ?? ""), password: encoder.encode(password?.value ?? "") };
    this.#sentAt = performance.now();
    try {
      this.#ports.ipc.send(LOGIN_CAPTURE_CHANNEL, {
        token: this.#token, origin: location.origin, ...secret,
        usernameField: username ? hintsOf(username) : null, passwordField: password ? hintsOf(password) : null,
      });
    } finally {
      secret.username.fill(0);
      secret.password.fill(0);
    }
    this.#stop();
  }

  /** The person pressed Enter or a sign-in button, or a form was submitted. */
  #submitted(scope: ParentNode): void {
    if (performance.now() - this.#sentAt < ONE_SIGN_IN_MS) return;
    const password = passwordIn(scope);
    if (password) return this.#send(usernameFor(scope, password), password);
    const username = usernameFor(scope, null);
    if (username && namesUser(username) && !inputsIn(scope).some((field) => isPassword(field) && visible(field))) this.#send(username, null);
  }

  #sendAttempt(): void {
    if (!this.#attempt || this.#attempt.field.value === "") return this.#stop();
    this.#send(this.#attempt.username, this.#attempt.field);
  }

  #settleSoon(): void {
    if (this.#attempt) this.#check ??= setTimeout(() => this.#settle(), 100);
  }

  /** Pages that sign in without a form: after a press and an answered request the address changes or the field goes away. */
  #settle(): void {
    this.#check = undefined;
    const attempt = this.#attempt;
    if (!attempt || !(attempt.moved || !visible(attempt.field))) return;
    // "Show password" may swap the field for another one that holds the same text.
    const twin = visible(attempt.field) ? undefined : this.#roots().flatMap(inputsIn).find((field) => visible(field) && field.value !== "" && field.value === attempt.field.value);
    if (twin) return this.#begin(twin);
    if (attempt.answered && performance.now() - attempt.pressedAt < PRESS_COUNTS_MS) return this.#sendAttempt();
    this.#forget ??= setTimeout(() => this.#stop(), FORGET_AFTER_MS);
  }
}

/** Listens to nothing in the page until main arms it. */
export function installLoginCapture(ports: CapturePorts): void {
  let watch: SignInWatch | undefined;
  const listen = (): SignInWatch => {
    const next = new SignInWatch(ports);
    addEventListener("input", next.onInput, true);
    addEventListener("keydown", next.onKeyDown, true);
    addEventListener("click", next.onClick, true);
    addEventListener("submit", next.onSubmit, true);
    // Main still knows this document as the sender here. At pagehide it may not.
    addEventListener("beforeunload", next.onLeave);
    (window as unknown as { readonly navigation: EventTarget }).navigation.addEventListener("currententrychange", next.onAddress);
    new PerformanceObserver((entries) => next.onResponses(entries.getEntries() as PerformanceResourceTiming[])).observe({ type: "resource" });
    return next;
  };
  ports.ipc.on(LOGIN_CONTROL_CHANNEL, (_event, control) => {
    if (control.type === "probe") return ports.ipc.send(LOGIN_STATE_CHANNEL, (watch ?? new SignInWatch(ports)).stateFor(control.request));
    if (control.type === "arm") watch ??= listen();
    watch?.arm(control.type === "arm" ? control.token : null);
  });
}
