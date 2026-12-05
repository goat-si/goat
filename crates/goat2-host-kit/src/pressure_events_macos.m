#import <Foundation/Foundation.h>
#import <IOKit/ps/IOPowerSources.h>
#import <dispatch/dispatch.h>
#import <notify.h>
#include <sys/socket.h>
#include <fcntl.h>
#include <unistd.h>

// Each block retains its own writer. Closing the reader on cancellation is safe even
// when an already queued block runs later: SO_NOSIGPIPE makes that write fail quietly.
@interface GoatPressureWriter : NSObject
@property(nonatomic) int fd;
@end
@implementation GoatPressureWriter
- (void)dealloc { if (_fd >= 0) close(_fd); }
- (void)wake { char byte = 1; (void)send(_fd, &byte, 1, 0); }
@end

@interface GoatPressureWatch : NSObject
@property(nonatomic, strong) GoatPressureWriter *writer;
@property(nonatomic, strong) id thermal;
@property(nonatomic, strong) dispatch_source_t memory;
@property(nonatomic) int powerToken;
@end
@implementation GoatPressureWatch
- (void)dealloc {
    if (_thermal) [[NSNotificationCenter defaultCenter] removeObserver:_thermal];
    if (_memory) dispatch_source_cancel(_memory);
    if (_powerToken >= 0) notify_cancel(_powerToken);
}
@end

// The reader is transferred to the caller. Individual registration failures do not
// disable the remaining sources; the periodic sampler remains authoritative.
void *goat_pressure_start(int writer_fd) {
    int one = 1;
    if (setsockopt(writer_fd, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof(one)) != 0) {
        close(writer_fd); return NULL;
    }
    GoatPressureWatch *watch = [GoatPressureWatch new];
    watch.powerToken = -1;
    GoatPressureWriter *writer = [GoatPressureWriter new];
    writer.fd = writer_fd;
    watch.writer = writer;
    dispatch_queue_t queue = dispatch_get_global_queue(QOS_CLASS_UTILITY, 0);
    watch.memory = dispatch_source_create(DISPATCH_SOURCE_TYPE_MEMORYPRESSURE, 0,
        DISPATCH_MEMORYPRESSURE_NORMAL | DISPATCH_MEMORYPRESSURE_WARN | DISPATCH_MEMORYPRESSURE_CRITICAL, queue);
    if (watch.memory) {
        dispatch_source_set_event_handler(watch.memory, ^{ [writer wake]; });
        dispatch_resume(watch.memory);
    }
    NSProcessInfo *process = [NSProcessInfo processInfo];
    (void)process.thermalState;
    watch.thermal = [[NSNotificationCenter defaultCenter]
        addObserverForName:NSProcessInfoThermalStateDidChangeNotification object:nil queue:nil
        usingBlock:^(__unused NSNotification *note) { [writer wake]; }];
    [writer wake]; // Close the read/subscribe race with an authoritative recheck.
    int token = -1;
    if (notify_register_dispatch(kIOPSNotifyPowerSource, &token, queue,
                                 ^(__unused int t) { [writer wake]; }) == NOTIFY_STATUS_OK) {
        watch.powerToken = token;
    }
    return (__bridge_retained void *)watch;
}

void goat_pressure_stop(void *handle) {
    if (handle) { GoatPressureWatch *watch = (__bridge_transfer GoatPressureWatch *)handle; (void)watch; }
}

// Tests post through the real Foundation observer, without changing machine state.
void goat_pressure_test_thermal(void) {
    [[NSNotificationCenter defaultCenter] postNotificationName:NSProcessInfoThermalStateDidChangeNotification object:nil];
}
