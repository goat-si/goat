// A Command key of the person finishes the open Korean syllable before a page gets the key. While one is open, Chromium gives the page a
// placeholder for the key and the app's menu nothing (render_widget_host_view_cocoa.mm, keyEvent:wasKeyEquivalent:), so Command-V or
// Command-Q did no more than finish the syllable. A press of the mouse finishes it in the same way. The keys of an agent are no events
// of macOS and do not come here. One export, watch(): boolean.
#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>

// The part of the stable Node-API this file uses (https://nodejs.org/api/n-api.html). Declared here because the repository has no Node
// headers. Electron exports these symbols, so the bundle links with -undefined dynamic_lookup.
typedef struct napi_env__ *napi_env;
typedef struct napi_value__ *napi_value;
typedef struct napi_callback_info__ *napi_callback_info;
typedef napi_value (*napi_callback)(napi_env, napi_callback_info);
extern int napi_get_boolean(napi_env, bool, napi_value *);
extern int napi_create_function(napi_env, const char *, size_t, napi_callback, void *, napi_value *);
extern int napi_set_named_property(napi_env, napi_value, const char *, napi_value);
enum { NapiOk = 0, NapiAutoLength = -1 };

/// Chromium's view of a page. The text fields of macOS, as in its dialogs, finish a syllable themselves.
static Class pageClass(void) { return NSClassFromString(@"RenderWidgetHostViewCocoa"); }

/// Japanese and Chinese stay with their input method: there the open text is a choice that the person has not made yet.
static bool writesKorean(void) {
  TISInputSourceRef source = TISCopyCurrentKeyboardInputSource();
  if (source == NULL) return false;
  NSArray *languages = (__bridge NSArray *)TISGetInputSourceProperty(source, kTISPropertyInputSourceLanguages);
  const bool isKorean = [languages.firstObject isEqual:@"ko"];
  CFRelease(source);
  return isKorean;
}

static void finishSyllable(NSEvent *event) {
  NSResponder *responder = event.window.firstResponder;
  if (!(event.modifierFlags & NSEventModifierFlagCommand) || ![responder isKindOfClass:pageClass()]) return;
  NSView<NSTextInputClient> *page = (NSView<NSTextInputClient> *)responder;
  if (!page.hasMarkedText || !writesKorean()) return;
  [page unmarkText];
  [page.inputContext discardMarkedText];
}

/// Returns whether this Chromium has the view that it looks for.
static napi_value watch(napi_env env, napi_callback_info info) {
  static id monitor;
  const bool isKnown = pageClass() != Nil;
  if (isKnown && monitor == nil) {
    monitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown handler:^NSEvent *(NSEvent *event) {
      finishSyllable(event);
      return event;
    }];
  }
  napi_value answer = NULL;
  napi_get_boolean(env, isKnown, &answer);
  return answer;
}

__attribute__((visibility("default"))) napi_value napi_register_module_v1(napi_env env, napi_value exports) {
  napi_value function;
  if (napi_create_function(env, "watch", NapiAutoLength, watch, NULL, &function) == NapiOk) {
    napi_set_named_property(env, exports, "watch", function);
  }
  return exports;
}
