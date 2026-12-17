#import "../quit.m"
#include <assert.h>

// Isolate the application delegate contract without launching a camera or
// sending input to the user's desktop.
@interface TestDelegate : NSObject <NSApplicationDelegate>
@end
@implementation TestDelegate
@end

@interface TestWindow : NSWindow
@property int closeRequests;
@end
@implementation TestWindow
- (void)makeKeyAndOrderFront:(id)sender { (void)sender; }
- (void)performClose:(id)sender { (void)sender; self.closeRequests++; }
@end

int main(void) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        TestDelegate *delegate = [TestDelegate new];
        NSApp.delegate = delegate;
        TestWindow *window = [[TestWindow alloc] initWithContentRect:NSMakeRect(0,0,200,100)
            styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
            backing:NSBackingStoreBuffered defer:NO];
        window.title = @"Desk Scanner";
        desk_scanner_install_quit_proxy();
        assert(NSApp.delegate == delegate);
        assert([delegate respondsToSelector:@selector(applicationShouldTerminate:)]);
        for (int i=0; i<3; ++i) {
            assert([NSApp.delegate applicationShouldTerminate:NSApp] == NSTerminateCancel);
        }
        dispatch_async(dispatch_get_main_queue(), ^{
            assert(window.closeRequests == 3);
            puts("PASS: original delegate retained, three quit attempts routed to root close");
            exit(0);
        });
        dispatch_main();
    }
}
