// The test app and the sender of tests/vault_fence_macos_input.rs, in one program so that one build serves both.
//
//   app <folder>             a window with one button and one text field. It writes what reaches it to <folder>.
//   server                   says whether the window server answers
//   key <pid>                posts one key press to that process alone
//   press <pid>              presses the button of that process through the Accessibility API
//   text <pid> <value>       sets the text of that process's field through the Accessibility API
//
// The sender addresses the process id it is given and nothing else. It never posts an event to the whole login session,
// because that would go to whatever app a person is using.
#import <ApplicationServices/ApplicationServices.h>
#import <Cocoa/Cocoa.h>

static NSString *folder;

static void record(NSString *name, NSString *text) {
    [text writeToFile:[folder stringByAppendingPathComponent:name]
           atomically:YES
             encoding:NSUTF8StringEncoding
                error:nil];
}

@interface Target : NSObject
@end
@implementation Target
- (void)pressed:(id)sender {
    record(@"pressed", @"yes");
}
@end

static int runApp(void) {
    NSApplication *app = [NSApplication sharedApplication];
    // No Dock icon, and the window never takes the focus from the person at this Mac.
    [app setActivationPolicy:NSApplicationActivationPolicyAccessory];
    NSWindow *window = [[NSWindow alloc] initWithContentRect:NSMakeRect(40, 40, 220, 90)
                                                   styleMask:NSWindowStyleMaskTitled
                                                     backing:NSBackingStoreBuffered
                                                       defer:NO];
    window.title = @"GOAT fence test";
    Target *target = [Target new];
    NSButton *button = [NSButton buttonWithTitle:@"Press" target:target action:@selector(pressed:)];
    button.frame = NSMakeRect(10, 10, 100, 30);
    NSTextField *field = [NSTextField textFieldWithString:@"before"];
    field.frame = NSMakeRect(10, 50, 200, 24);
    [window.contentView addSubview:button];
    [window.contentView addSubview:field];
    [window orderBack:nil];
    [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown
                                          handler:^NSEvent *(NSEvent *event) {
                                              record(@"key", [NSString stringWithFormat:@"%d", event.keyCode]);
                                              return nil;
                                          }];
    [NSTimer scheduledTimerWithTimeInterval:0.05
                                    repeats:YES
                                      block:^(NSTimer *timer) {
                                          record(@"text", field.stringValue);
                                          record(@"ready", @"yes");
                                      }];
    // The test stops the app. This is for a test that was killed itself.
    [NSTimer scheduledTimerWithTimeInterval:300
                                    repeats:NO
                                      block:^(NSTimer *timer) {
                                          exit(0);
                                      }];
    [app run];
    return 0;
}

static AXUIElementRef findRole(AXUIElementRef element, CFStringRef wanted, int depth) {
    CFTypeRef role = NULL;
    AXUIElementCopyAttributeValue(element, kAXRoleAttribute, &role);
    if (role && CFEqual(role, wanted)) {
        return (AXUIElementRef)CFRetain(element);
    }
    CFTypeRef children = NULL;
    if (depth == 0 || AXUIElementCopyAttributeValue(element, kAXChildrenAttribute, &children) != kAXErrorSuccess) {
        return NULL;
    }
    for (id child in (__bridge NSArray *)children) {
        AXUIElementRef found = findRole((__bridge AXUIElementRef)child, wanted, depth - 1);
        if (found) {
            return found;
        }
    }
    return NULL;
}

static int postKey(pid_t pid) {
    for (int down = 1; down >= 0; down--) {
        // F17: no app and no system shortcut uses it.
        CGEventRef event = CGEventCreateKeyboardEvent(NULL, 64, down == 1);
        if (!event) {
            fprintf(stderr, "no event\n");
            return 1;
        }
        CGEventPostToPid(pid, event);
        CFRelease(event);
    }
    // Posting is asynchronous.
    [NSThread sleepForTimeInterval:0.3];
    return 0;
}

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        NSString *what = argc > 1 ? @(argv[1]) : @"";
        if ([what isEqual:@"server"]) {
            // The window server itself always has windows.
            CFArrayRef windows = CGWindowListCopyWindowInfo(kCGWindowListOptionAll, kCGNullWindowID);
            printf("window server: %s\n", windows && CFArrayGetCount(windows) > 0 ? "yes" : "no");
            return 0;
        }
        if (argc < 3) {
            return 2;
        }
        if ([what isEqual:@"app"]) {
            folder = @(argv[2]);
            return runApp();
        }
        pid_t pid = atoi(argv[2]);
        if (pid <= 1) {
            return 2;
        }
        if ([what isEqual:@"key"]) {
            return postKey(pid);
        }
        BOOL press = [what isEqual:@"press"];
        AXUIElementRef app = AXUIElementCreateApplication(pid);
        AXUIElementSetMessagingTimeout(app, 5);
        AXUIElementRef element = findRole(app, press ? kAXButtonRole : kAXTextFieldRole, 6);
        if (!element) {
            CFTypeRef role = NULL;
            fprintf(stderr, "no element, error %d\n", AXUIElementCopyAttributeValue(app, kAXRoleAttribute, &role));
            return 1;
        }
        AXError error = press ? AXUIElementPerformAction(element, kAXPressAction)
                              : AXUIElementSetAttributeValue(element, kAXValueAttribute,
                                                             (__bridge CFStringRef) @(argc > 3 ? argv[3] : ""));
        fprintf(stderr, "error %d\n", error);
        return error == kAXErrorSuccess ? 0 : 1;
    }
}
