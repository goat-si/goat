// What a guest page's preload and Electron main say to each other about a sign-in. The preload bundles this file on its
// own, so it imports nothing.
export const LOGIN_CAPTURE_CHANNEL = "preview:login-capture";
export const LOGIN_STATE_CHANNEL = "preview:login-state";
export const LOGIN_CONTROL_CHANNEL = "preview:login-control";

/** A submitted sign-in. */
export interface LoginCapture {
  readonly token: string;
  readonly origin: string;
  readonly username: Uint8Array;
  readonly password: Uint8Array;
}

export interface LoginPageState {
  readonly request: number;
  readonly passwordVisible: boolean;
  readonly error: boolean;
  readonly loading: boolean;
}

export type LoginControl =
  | { readonly type: "arm"; readonly token: string }
  | { readonly type: "disarm" }
  | { readonly type: "probe"; readonly request: number };
