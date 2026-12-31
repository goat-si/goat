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
