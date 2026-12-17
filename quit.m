#import <AppKit/AppKit.h>
#import <objc/runtime.h>

// winit requires its original delegate to remain installed. Supply only
// the optional termination method it leaves unimplemented. Let the root
// window handle Quit exactly like a click on its close button.
static __weak NSWindow *root;
static NSApplicationTerminateReply requestClose(id self, SEL cmd, NSApplication *app) {
    (void)self;
    (void)cmd;
    (void)app;
    NSWindow *window = root;
    if (!window) return NSTerminateNow;
    dispatch_async(dispatch_get_main_queue(), ^{
        [window makeKeyAndOrderFront:nil];
        [window performClose:nil];
    });
    return NSTerminateCancel;
}

void desk_scanner_install_quit_proxy(void) {
    if (root || !NSApp.delegate) return;
    for (NSWindow *window in NSApp.windows) {
        if (![window.title isEqualToString:@"Desk Scanner"]) continue;
        root = window;
        SEL action = @selector(applicationShouldTerminate:);
        struct objc_method_description method =
            protocol_getMethodDescription(@protocol(NSApplicationDelegate), action, NO, YES);
        class_addMethod([NSApp.delegate class], action, (IMP)requestClose, method.types);
        break;
    }
}
