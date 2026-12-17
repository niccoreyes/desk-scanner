#import <AppKit/AppKit.h>
#import <ImageIO/ImageIO.h>
#import <ImageIO/CGImageProperties.h>
#import <string.h>

// Native macOS Continuity Camera import ("Import from iPhone" / Take Photo).
//
// Integration (public AppKit contract): a menu item whose identifier is
// NSMenuItemImportFromDeviceIdentifier is populated by the system with
// nearby iPhone devices. After the user takes a photo on the iPhone, the
// system delivers the image on a pasteboard to the responder returned by
// -validRequestorForSendType:returnType: via -readSelectionFromPasteboard:.
//
// This file owns only that bridge. It never replaces the winit application
// or window delegates (see quit.m): a small proxy responder is inserted
// into the root window's responder chain, and the import item is added to
// the existing main menu (File) without removing anything.
//
// C contract (all called on the main thread):
//   install_photo_import()  - idempotent; call from every UI update.
//   show_photo_import()     - called by the high-resolution iPhone button;
//                             presents the system import item as a pop-up.
//   take_imported_photo()   - returns the queued +1 CGImageRef (caller
//                             releases it) or NULL when nothing is queued.
//   photo_import_error()    - returns a queued error string once, then
//                             NULL. Copy it before the next call; the
//                             pointer is released by the next call here.

static const NSUInteger kMaxPhotoSide = 8192;

static NSString *const kNoWindowMessage =
    @"Could not show the iPhone photo import because the Desk Scanner window was not found. "
     "Fallback: use Import... to choose image files, or scan with the Desk View camera.";
static NSString *const kNoPhotoMessage =
    @"No photo was received from your iPhone. Make sure your iPhone is nearby and unlocked, "
     "Bluetooth and Wi-Fi are on, and both devices use the same Apple Account, then take the "
     "photo when prompted. Fallback: use Import... to choose image files, or scan with the "
     "Desk View camera.";
static NSString *const kDecodeMessage =
    @"The photo from your iPhone could not be read as an image. Try taking the photo again. "
     "Fallback: use Import... to choose image files, or scan with the Desk View camera.";
static NSString *const kTooLargeMessage =
    @"That iPhone photo is larger than Desk Scanner's 8192-pixel safety limit, so it was not "
     "imported. Fallback: use Import... to resize the image file first, or scan with the "
     "Desk View camera.";

// Pasteboard image types accepted from the import pasteboard. Restricted
// to raster image types readable by NSImage/ImageIO; no other types (and
// no generic pasteboard contents) are ever consumed.
static BOOL DeskIsImagePasteboardType(NSString *type) {
    if (!type.length) return NO;
    if ([type isEqualToString:NSPasteboardTypeTIFF] ||
        [type isEqualToString:NSPasteboardTypePNG] ||
        [type isEqualToString:@"public.jpeg"] ||
        [type isEqualToString:@"public.heic"] ||
        [type isEqualToString:@"public.heif"]) {
        return YES;
    }
    return [NSImage.imageTypes containsObject:type];
}

static NSArray<NSString *> *DeskPreferredImageTypes(void) {
    NSMutableArray<NSString *> *types = [@[
        NSPasteboardTypeTIFF, NSPasteboardTypePNG,
        @"public.jpeg", @"public.heic", @"public.heif",
    ] mutableCopy];
    for (NSString *type in NSImage.imageTypes) {
        if (![types containsObject:type]) [types addObject:type];
    }
    return types;
}

// Decodes the first image on the pasteboard at full resolution with its
// stored orientation applied, downscaling only past the safety bound.
// Consume only image bytes provided by the service. File ownership
// remains with the sender.
static CGImageRef DeskDecodePhoto(NSPasteboard *pboard, NSString **errorOut) {
    NSData *data = nil;
    NSString *type = [pboard availableTypeFromArray:DeskPreferredImageTypes()];
    if (type) data = [pboard dataForType:type];
    if (!data.length) {
        if (errorOut) *errorOut = kNoPhotoMessage;
        return NULL;
    }

    CGImageSourceRef source = CGImageSourceCreateWithData(
        (__bridge CFDataRef)data,
        (__bridge CFDictionaryRef)@{ (id)kCGImageSourceShouldCacheImmediately: @YES });
    if (!source) {
        if (errorOut) *errorOut = kDecodeMessage;
        return NULL;
    }
    // Reject past the safety bound before decoding; the thumbnail cap
    // below is a second guard if source metadata understates the size.
    NSDictionary *properties = (__bridge_transfer NSDictionary *)
        CGImageSourceCopyPropertiesAtIndex(source, 0, NULL);
    NSNumber *pixelWidth = properties[(id)kCGImagePropertyPixelWidth];
    NSNumber *pixelHeight = properties[(id)kCGImagePropertyPixelHeight];
    if ((pixelWidth && pixelWidth.unsignedIntegerValue > kMaxPhotoSide) ||
        (pixelHeight && pixelHeight.unsignedIntegerValue > kMaxPhotoSide)) {
        CFRelease(source);
        if (errorOut) *errorOut = kTooLargeMessage;
        return NULL;
    }
    NSDictionary *options = @{
        (id)kCGImageSourceCreateThumbnailFromImageAlways: @YES,
        (id)kCGImageSourceCreateThumbnailWithTransform: @YES, // apply EXIF orientation
        (id)kCGImageSourceThumbnailMaxPixelSize: @(kMaxPhotoSide),
    };
    CGImageRef image = CGImageSourceCreateThumbnailAtIndex(
        source, 0, (__bridge CFDictionaryRef)options);
    CFRelease(source);
    if (!image) {
        if (errorOut) *errorOut = kDecodeMessage;
        return NULL;
    }
    if (CGImageGetWidth(image) > kMaxPhotoSide ||
        CGImageGetHeight(image) > kMaxPhotoSide) {
        CGImageRelease(image);
        if (errorOut) *errorOut = kTooLargeMessage;
        return NULL;
    }
    return image; // +1, owned by the caller
}

// ---------------------------------------------------------------------------
// Queued result. The pasteboard callback may run off the main thread in
// principle, so results hop to the main queue before waking the root
// window; storage itself is lock-guarded and takes are destructive.
// ---------------------------------------------------------------------------

static NSObject *stateLock;
static CGImageRef pendingImage;
static NSString *pendingError;
static char *lastErrorBuffer;

static void DeskEnsureStateLock(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{ stateLock = [NSObject new]; });
}

static void DeskStoreImage(CGImageRef image) { // transfers the +1
    @synchronized (stateLock) {
        if (pendingImage) CGImageRelease(pendingImage);
        pendingImage = image;
    }
}

static void DeskStoreError(NSString *message) {
    @synchronized (stateLock) { pendingError = [message copy]; }
}

static void DeskQueueImage(CGImageRef image) { // transfers the +1
    if ([NSThread isMainThread]) {
        DeskStoreImage(image);
    } else {
        dispatch_async(dispatch_get_main_queue(), ^{ DeskStoreImage(image); });
    }
}

static void DeskQueueError(NSString *message) {
    if ([NSThread isMainThread]) {
        DeskStoreError(message);
    } else {
        dispatch_async(dispatch_get_main_queue(), ^{ DeskStoreError(message); });
    }
}

// Finds the egui root window the same way quit.m does: exact title match.
static NSWindow *DeskRootWindow(void) {
    NSWindow *fallback = nil;
    for (NSWindow *window in NSApp.windows) {
        if (![window.title isEqualToString:@"Desk Scanner"]) continue;
        if (window.isKeyWindow || window.isMainWindow) return window;
        if (!fallback) fallback = window;
    }
    return fallback;
}

// Pokes the root window so the egui/winit loop runs an update promptly and
// can take the queued photo (or surface the queued error).
static void DeskWakeRoot(NSWindow *window) {
    if (!window || !NSApp) return;
    [window.contentView setNeedsDisplay:YES];
    NSEvent *event = [NSEvent otherEventWithType:NSEventTypeApplicationDefined
                                        location:[NSEvent mouseLocation]
                                   modifierFlags:0
                                       timestamp:[[NSDate date] timeIntervalSinceReferenceDate]
                                    windowNumber:window.windowNumber
                                         context:nil
                                          subtype:0
                                            data1:0
                                            data2:0];
    if (event) [NSApp postEvent:event atStart:NO];
}

// ---------------------------------------------------------------------------
// Proxy responder. Inserted into the responder chain ahead of the window
// delegate so the system import finds it via validRequestor... without
// touching winit's delegate object. All other responder behavior is the
// default forwarding to nextResponder.
// ---------------------------------------------------------------------------

@interface DeskScannerPhotoImportResponder : NSResponder
@end

@implementation DeskScannerPhotoImportResponder

- (id)validRequestorForSendType:(NSString *)sendType returnType:(NSString *)returnType {
    // The import delivers an image as the return type. Accept the nil/nil
    // query as well: -readSelectionFromPasteboard: below verifies real
    // image data before accepting anything.
    if (DeskIsImagePasteboardType(returnType)) return self;
    if (!sendType && !returnType) return self;
    return [super validRequestorForSendType:sendType returnType:returnType];
}

- (BOOL)readSelectionFromPasteboard:(NSPasteboard *)pboard {
    @autoreleasepool {
        if (!pboard) {
            DeskQueueError(kNoPhotoMessage);
            return NO;
        }
        NSString *error = nil;
        CGImageRef image = DeskDecodePhoto(pboard, &error);
        NSWindow *root = DeskRootWindow();
        if (!image) {
            DeskQueueError(error ?: kDecodeMessage);
            if ([NSThread isMainThread]) DeskWakeRoot(root);
            return NO;
        }
        DeskQueueImage(image); // ownership transferred
        if ([NSThread isMainThread]) DeskWakeRoot(root);
        return YES;
    }
}

@end

static DeskScannerPhotoImportResponder *DeskSharedResponder(void) {
    static DeskScannerPhotoImportResponder *responder;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        responder = [[DeskScannerPhotoImportResponder alloc] init];
    });
    return responder;
}

static BOOL DeskProxyInChain(NSWindow *window, DeskScannerPhotoImportResponder *proxy) {
    if (window.nextResponder == proxy) return YES;
    id node = window.firstResponder;
    for (NSUInteger i = 0; node && i < 256; i++) {
        if (node == proxy) return YES;
        if (node == window) break;
        node = [node nextResponder];
    }
    return NO;
}

// Inserts the proxy ahead of the window (and, as a fallback for chains
// AppKit computes dynamically, just before the window in the first
// responder's walk). Previous successors are preserved, never skipped.
static void DeskEnsureProxyInChain(NSWindow *window) {
    DeskScannerPhotoImportResponder *proxy = DeskSharedResponder();
    @try {
        if (window.nextResponder != proxy) {
            proxy.nextResponder = window.nextResponder;
            window.nextResponder = proxy;
        }
        if (DeskProxyInChain(window, proxy)) return;
        id node = window.firstResponder;
        for (NSUInteger i = 0; node && node != window && i < 256; i++) {
            id next = [node nextResponder];
            if (next == proxy) return;
            if (next == window) {
                [node setNextResponder:proxy];
                proxy.nextResponder = window;
                return;
            }
            node = next;
        }
    } @catch (NSException *exception) {
        (void)exception; // chain surgery is best-effort; never crash the app
    }
}

static NSMenuItem *DeskMakeImportItem(void) {
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:@"Import from iPhone"
                                                  action:NULL
                                           keyEquivalent:@""];
    item.identifier = NSMenuItemImportFromDeviceIdentifier;
    return item;
}

static BOOL DeskMenuContainsImportItem(NSMenu *menu, NSUInteger depth) {
    if (!menu || depth > 8) return NO;
    for (NSMenuItem *item in menu.itemArray) {
        if ([item.identifier isEqualToString:NSMenuItemImportFromDeviceIdentifier]) {
            return YES;
        }
        if (item.submenu && DeskMenuContainsImportItem(item.submenu, depth + 1)) {
            return YES;
        }
    }
    return NO;
}

// Adds the system import item to the main menu's File menu, creating File
// only when the app has none. Existing menus and items are preserved.
static void DeskEnsureMainMenuImportItem(void) {
    NSMenu *mainMenu = NSApp.mainMenu;
    if (!mainMenu) {
        mainMenu = [[NSMenu alloc] initWithTitle:@""];
        NSApp.mainMenu = mainMenu;
        NSMenu *appMenu = [[NSMenu alloc]
            initWithTitle:NSProcessInfo.processInfo.processName ?: @"Desk Scanner"];
        NSMenuItem *appTitle = [[NSMenuItem alloc] initWithTitle:appMenu.title
                                                          action:NULL
                                                   keyEquivalent:@""];
        appTitle.submenu = appMenu;
        [mainMenu addItem:appTitle];
        [appMenu addItem:[[NSMenuItem alloc] initWithTitle:@"Quit Desk Scanner"
                                                    action:@selector(terminate:)
                                             keyEquivalent:@"q"]];
    }
    if (DeskMenuContainsImportItem(mainMenu, 0)) return;

    NSMenu *fileMenu = nil;
    for (NSMenuItem *item in mainMenu.itemArray) {
        if (item.submenu && [item.title isEqualToString:@"File"]) {
            fileMenu = item.submenu;
            break;
        }
    }
    if (!fileMenu) {
        NSMenuItem *fileTitle = [[NSMenuItem alloc] initWithTitle:@"File"
                                                           action:NULL
                                                    keyEquivalent:@""];
        fileMenu = [[NSMenu alloc] initWithTitle:@"File"];
        fileTitle.submenu = fileMenu;
        [mainMenu addItem:fileTitle];
    }
    [fileMenu addItem:DeskMakeImportItem()];
}

static void DeskInstall(void) {
    @autoreleasepool {
        DeskEnsureStateLock();
        if (!NSApp) return;
        NSWindow *window = DeskRootWindow();
        if (!window) return; // retried on the next update
        DeskEnsureProxyInChain(window);
        DeskEnsureMainMenuImportItem();
    }
}

// ---------------------------------------------------------------------------
// C entry points
// ---------------------------------------------------------------------------

void install_photo_import(void) {
    if (![NSThread isMainThread]) {
        dispatch_async(dispatch_get_main_queue(), ^{ install_photo_import(); });
        return;
    }
    DeskInstall();
}

void show_photo_import(void) {
    // Deferred off the caller's egui pass: menu tracking runs its own
    // nested event loop and must not re-enter the update that clicked.
    dispatch_async(dispatch_get_main_queue(), ^{
        @autoreleasepool {
            DeskEnsureStateLock();
            if (!NSApp) {
                DeskStoreError(kNoWindowMessage);
                return;
            }
            NSWindow *window = DeskRootWindow();
            if (!window) {
                DeskStoreError(kNoWindowMessage);
                return;
            }
            DeskEnsureProxyInChain(window);
            DeskEnsureMainMenuImportItem();

            NSMenu *menu = [[NSMenu alloc] initWithTitle:@"Import from iPhone"];
            [menu addItem:DeskMakeImportItem()];
            [menu addItem:[NSMenuItem separatorItem]];
            NSMenuItem *fallback = [[NSMenuItem alloc]
                initWithTitle:@"No iPhone nearby? Use Import... for image files."
                       action:NULL
                keyEquivalent:@""];
            fallback.enabled = NO;
            [menu addItem:fallback];

            NSView *view = window.contentView;
            NSPoint location = NSZeroPoint;
            if (view) {
                NSRect bounds = [view convertRect:view.bounds fromView:nil];
                NSPoint mouse = [NSEvent mouseLocation];
                location = NSMakePoint(MAX(bounds.origin.x,
                                           MIN(bounds.origin.x + bounds.size.width, mouse.x)),
                                       MAX(bounds.origin.y,
                                           MIN(bounds.origin.y + bounds.size.height, mouse.y)));
            }
            [menu popUpMenuPositioningItem:nil atLocation:location inView:view];
            // Selection hands off to the system asynchronously; the photo
            // (or an error) arrives later via the pasteboard callback.
        }
    });
}

CGImageRef take_imported_photo(void) {
    DeskEnsureStateLock();
    @synchronized (stateLock) {
        CGImageRef image = pendingImage;
        pendingImage = NULL;
        return image; // +1 ownership transfers to the caller
    }
}

const char *photo_import_error(void) {
    DeskEnsureStateLock();
    @synchronized (stateLock) {
        free(lastErrorBuffer);
        lastErrorBuffer = NULL;
        if (!pendingError) return NULL;
        lastErrorBuffer = strdup(pendingError.UTF8String ?: "");
        pendingError = nil;
        return lastErrorBuffer; // valid until the next call here
    }
}
