// Reads macOS notification settings inside the app's own process: UNUserNotificationCenter answers for the bundle of the
// process that asks, so a separate helper would read its own settings. One export, read(): Promise<object>. It never asks
// for permission: neither UserNotifications authorization nor Focus access is requested here, only the current state is read.
#import <Foundation/Foundation.h>
#import <Intents/Intents.h>
#import <UserNotifications/UserNotifications.h>

// The part of the stable Node-API this file uses (https://nodejs.org/api/n-api.html). Declared here because the repository has
// no Node headers. Electron and Node export these symbols, so the bundle links with -undefined dynamic_lookup.
typedef struct napi_env__ *napi_env;
typedef struct napi_value__ *napi_value;
typedef struct napi_deferred__ *napi_deferred;
typedef struct napi_callback_info__ *napi_callback_info;
typedef struct napi_threadsafe_function__ *napi_threadsafe_function;
typedef napi_value (*napi_callback)(napi_env, napi_callback_info);
typedef void (*napi_finalize)(napi_env, void *, void *);
typedef void (*napi_threadsafe_function_call_js)(napi_env, napi_value, void *, void *);
extern int napi_create_promise(napi_env, napi_deferred *, napi_value *);
extern int napi_resolve_deferred(napi_env, napi_deferred, napi_value);
extern int napi_create_object(napi_env, napi_value *);
extern int napi_create_int32(napi_env, int32_t, napi_value *);
extern int napi_get_boolean(napi_env, bool, napi_value *);
extern int napi_get_null(napi_env, napi_value *);
extern int napi_create_string_utf8(napi_env, const char *, size_t, napi_value *);
extern int napi_set_named_property(napi_env, napi_value, const char *, napi_value);
extern int napi_create_function(napi_env, const char *, size_t, napi_callback, void *, napi_value *);
extern int napi_create_threadsafe_function(napi_env, napi_value, napi_value, napi_value, size_t, size_t, void *, napi_finalize,
                                           void *, napi_threadsafe_function_call_js, napi_threadsafe_function *);
extern int napi_call_threadsafe_function(napi_threadsafe_function, void *, int);
extern int napi_release_threadsafe_function(napi_threadsafe_function, int);
enum { NapiOk = 0, NapiClosing = 16, NapiAutoLength = -1, NapiBlocking = 1, NapiRelease = 0 };

typedef struct {
  bool bundled;
  bool read;
  int32_t authorization;
  int32_t alert;
  int32_t alertStyle;
  int32_t focused; // 1 on, 0 off, -1 not readable without asking
} Reading;

static bool runsFromAppBundle(void) {
  NSBundle *bundle = [NSBundle mainBundle];
  return bundle.bundleIdentifier.length > 0 && [bundle.bundlePath.pathExtension isEqualToString:@"app"];
}

static int32_t focusWithoutAsking(void) {
  if (@available(macOS 12.0, *)) {
    @try {
      INFocusStatusCenter *center = [INFocusStatusCenter defaultCenter];
      if (center.authorizationStatus != INFocusStatusAuthorizationStatusAuthorized) return -1;
      NSNumber *focused = center.focusStatus.isFocused;
      return focused == nil ? -1 : (focused.boolValue ? 1 : 0);
    } @catch (NSException *exception) {
      return -1;
    }
  }
  return -1;
}

static void setInt(napi_env env, napi_value object, const char *name, int32_t number) {
  napi_value value;
  if (napi_create_int32(env, number, &value) == NapiOk) napi_set_named_property(env, object, name, value);
}

static void setBool(napi_env env, napi_value object, const char *name, bool flag) {
  napi_value value;
  if (napi_get_boolean(env, flag, &value) == NapiOk) napi_set_named_property(env, object, name, value);
}

static napi_value readingObject(napi_env env, Reading reading) {
  napi_value object;
  if (napi_create_object(env, &object) != NapiOk) return NULL;
  setBool(env, object, "bundled", reading.bundled);
  setBool(env, object, "read", reading.read);
  if (reading.read) {
    setInt(env, object, "authorization", reading.authorization);
    setInt(env, object, "alert", reading.alert);
    setInt(env, object, "alertStyle", reading.alertStyle);
    if (reading.focused >= 0) setBool(env, object, "focused", reading.focused == 1);
  }
  return object;
}

// Runs on the JavaScript thread. env is NULL while the process shuts down: only the memory is left to free then.
static void settle(napi_env env, napi_value callback, void *context, void *data) {
  Reading *reading = data;
  if (env != NULL) {
    napi_value object = readingObject(env, *reading);
    if (object != NULL) napi_resolve_deferred(env, (napi_deferred)context, object);
  }
  free(reading);
}

static void deliver(napi_threadsafe_function done, Reading reading) {
  Reading *copy = malloc(sizeof(Reading));
  if (copy != NULL) {
    *copy = reading;
    int status = napi_call_threadsafe_function(done, copy, NapiBlocking);
    if (status != NapiOk) free(copy);
    // The app is quitting: the call gave up this thread's hold, and done may already be freed.
    if (status == NapiClosing) return;
  }
  napi_release_threadsafe_function(done, NapiRelease);
}

static napi_value readSettings(napi_env env, napi_callback_info info) {
  napi_deferred deferred;
  napi_value promise;
  if (napi_create_promise(env, &deferred, &promise) != NapiOk) return NULL;
  Reading none = {.bundled = runsFromAppBundle(), .read = false, .focused = -1};
  // currentNotificationCenter raises in a process without an app bundle (node, tests).
  if (!none.bundled) {
    napi_resolve_deferred(env, deferred, readingObject(env, none));
    return promise;
  }
  napi_value name;
  napi_threadsafe_function done;
  if (napi_create_string_utf8(env, "goat2NotificationStatus", NapiAutoLength, &name) != NapiOk ||
      napi_create_threadsafe_function(env, NULL, NULL, name, 0, 1, NULL, NULL, deferred, settle, &done) != NapiOk) {
    napi_resolve_deferred(env, deferred, readingObject(env, none));
    return promise;
  }
  @try {
    [[UNUserNotificationCenter currentNotificationCenter]
        getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
          deliver(done, (Reading){.bundled = true,
                                  .read = true,
                                  .authorization = (int32_t)settings.authorizationStatus,
                                  .alert = (int32_t)settings.alertSetting,
                                  .alertStyle = (int32_t)settings.alertStyle,
                                  .focused = focusWithoutAsking()});
        }];
  } @catch (NSException *exception) {
    deliver(done, none);
  }
  return promise;
}

__attribute__((visibility("default"))) napi_value napi_register_module_v1(napi_env env, napi_value exports) {
  napi_value read;
  if (napi_create_function(env, "read", NapiAutoLength, readSettings, NULL, &read) == NapiOk) {
    napi_set_named_property(env, exports, "read", read);
  }
  return exports;
}
