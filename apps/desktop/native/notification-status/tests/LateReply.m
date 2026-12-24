// The real add-on with a stand-in notification center that answers 300 ms later, from its own queue as macOS does.
// macNotificationSettings.test.ts ends the asking thread before that answer; LATE_REPLY_ENDS then ends the process once the
// answer was handed over, so the test waits for the event and not for a time.
#import <Foundation/Foundation.h>
#import <Intents/Intents.h>
#import <UserNotifications/UserNotifications.h>

@interface LateCenter : NSObject
+ (instancetype)currentNotificationCenter;
- (void)getNotificationSettingsWithCompletionHandler:(void (^)(UNNotificationSettings *))done;
@end
@implementation LateCenter
+ (instancetype)currentNotificationCenter {
  return [self new];
}
- (void)getNotificationSettingsWithCompletionHandler:(void (^)(UNNotificationSettings *))done {
  dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 300 * NSEC_PER_MSEC), dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), ^{
    done(nil);
    if (getenv("LATE_REPLY_ENDS") != NULL) {
      puts("\"alive\"");
      fflush(stdout);
      _exit(0);
    }
  });
}
@end

@interface AppBundle : NSObject
@property(readonly) NSString *bundleIdentifier;
@property(readonly) NSString *bundlePath;
@end
@implementation AppBundle
- (NSString *)bundleIdentifier {
  return @"si.goat.test";
}
- (NSString *)bundlePath {
  return @"/Test.app";
}
@end
@interface NSBundle (Test)
+ (NSBundle *)testBundle;
@end
@implementation NSBundle (Test)
+ (NSBundle *)testBundle {
  return (NSBundle *)[AppBundle new];
}
@end

#define UNUserNotificationCenter LateCenter
#define mainBundle testBundle
#include "../NotificationStatus.m"
