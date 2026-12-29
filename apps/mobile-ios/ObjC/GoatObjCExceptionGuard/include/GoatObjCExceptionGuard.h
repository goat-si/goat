#import <Foundation/Foundation.h>

NS_ASSUME_NONNULL_BEGIN

/// Turns an Objective-C exception into an error. Swift cannot catch one, so it would end the app.
///
/// Code that an exception leaves does not clean up after itself. Keep the block to the calls that can raise one, and give up the objects
/// they worked on.
NS_SWIFT_SENDABLE
@interface GoatObjCExceptionGuard : NSObject
/// Runs the block at once. The error has the name of the exception as its domain and its reason as its description.
+ (BOOL)performBlock:(void(NS_NOESCAPE ^)(void))block error:(NSError *_Nullable *_Nullable)error NS_SWIFT_NAME(perform(_:));
- (instancetype)init NS_UNAVAILABLE;
@end

NS_ASSUME_NONNULL_END
