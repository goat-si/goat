// Tiny dependency-free bridge so both native GOAT 2 settings pages and lifted v1 settings screens
// can surface GOAT 1's partial-save "All environments" toast without a circular @v1/surfaces import.

export type SettingsScopeToastType = "error" | "warning" | "info" | "success";

export type SettingsScopeToastFn = (
  type: SettingsScopeToastType,
  title: string,
  description?: string,
) => void;

let registeredToast: SettingsScopeToastFn | null = null;

export function registerSettingsScopeToast(fn: SettingsScopeToastFn | null): void {
  registeredToast = fn;
}

export function emitSettingsScopeToast(
  type: SettingsScopeToastType,
  title: string,
  description?: string,
): void {
  registeredToast?.(type, title, description);
}
