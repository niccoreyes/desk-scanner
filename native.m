#import <AppKit/AppKit.h>
#import <AVFoundation/AVFoundation.h>
#import <Vision/Vision.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>

// The capture queue owns session changes. Only the latest buffer crosses
// to the UI thread, which takes a retained snapshot before rendering.
void live_detect_submit(CVPixelBufferRef buffer);
@interface Camera : NSObject <AVCaptureVideoDataOutputSampleBufferDelegate>
@property (atomic, strong) id frame;
@property (atomic, assign) unsigned long long frameSeq;
@property (atomic, assign) double frameStamp;
@property (atomic, assign) NSTimeInterval lastActivity;
@property (atomic, copy) NSString *error;
@property (atomic, copy) NSString *deviceID;
@property (atomic, strong) AVCaptureSession *session;
- (void)receiveSample:(CMSampleBufferRef)sample;
@end
@implementation Camera
- (void)captureOutput:(AVCaptureOutput *)output didOutputSampleBuffer:(CMSampleBufferRef)sample
       fromConnection:(AVCaptureConnection *)connection {
    [self receiveSample:sample];
}
- (void)receiveSample:(CMSampleBufferRef)sample {
    CVPixelBufferRef buffer = CMSampleBufferGetImageBuffer(sample);
    if (!buffer) return;
    CMTime ts = CMSampleBufferGetPresentationTimeStamp(sample);
    double stamp = CMTIME_IS_VALID(ts) ? CMTimeGetSeconds(ts) : 0;
    @synchronized (self) {
        self.frame = (__bridge id)buffer;
        self.frameStamp = stamp;
        self.lastActivity = NSProcessInfo.processInfo.systemUptime;
        self.frameSeq += 1;
    }
    live_detect_submit(buffer);
}
@end

static Camera *camera;
static dispatch_queue_t queue;
static NSArray<AVCaptureDevice *> *devices;
static CIContext *context;

static void ensure_init(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        queue = dispatch_queue_create("desk.capture", DISPATCH_QUEUE_SERIAL);
        context = [CIContext contextWithOptions:nil];
    });
}
static void stop_session_async(Camera *old) {
    if (!old || !queue) return;
    dispatch_async(queue, ^{ [old.session stopRunning]; old.session = nil; });
}

int discover(void) {
    ensure_init();
    // Full-sensor cameras first (built-in, then external/iPhone), Desk View
    // last: Desk View is a cropped, upscaled view of the same sensor.
    NSArray *found = [AVCaptureDeviceDiscoverySession discoverySessionWithDeviceTypes:
        @[AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceTypeExternal,
          AVCaptureDeviceTypeContinuityCamera, AVCaptureDeviceTypeDeskViewCamera]
        mediaType:AVMediaTypeVideo position:AVCaptureDevicePositionUnspecified].devices;
    devices = [found sortedArrayUsingComparator:^NSComparisonResult(AVCaptureDevice *a, AVCaptureDevice *b) {
        int (^rank)(AVCaptureDevice *) = ^int(AVCaptureDevice *d) {
            if ([d.deviceType isEqualToString:AVCaptureDeviceTypeBuiltInWideAngleCamera]) return 0;
            if ([d.deviceType isEqualToString:AVCaptureDeviceTypeDeskViewCamera]) return 3;
            if ([d.localizedName rangeOfString:@"Virtual"].location != NSNotFound) return 4;
            return 1;
        };
        return [@(rank(a)) compare:@(rank(b))];
    }];
    if (camera.session && camera.deviceID) {
        BOOL present = NO;
        for (AVCaptureDevice *d in devices)
            if ([d.uniqueID isEqualToString:camera.deviceID]) { present = YES; break; }
        if (!present) {
            camera.error = @"The camera disconnected. Reconnect the camera, then retry.";
            @synchronized (camera) { camera.frame = nil; }
            stop_session_async(camera);
        }
    }
    return (int)devices.count;
}
const char *device_name(int i) {
    if (i < 0 || i >= (int)devices.count) return "";
    AVCaptureDevice *d = devices[i];
    CMVideoDimensions best = {0, 0};
    for (AVCaptureDeviceFormat *f in d.formats) {
        CMVideoDimensions v = CMVideoFormatDescriptionGetDimensions(f.formatDescription);
        if (v.width > v.height && (long)v.width * v.height > (long)best.width * best.height) best = v;
    }
    static char name[256];
    snprintf(name, sizeof name, "%s · %d×%d", d.localizedName.UTF8String ?: "Camera", best.width, best.height);
    return name;
}
// Largest-pixel format, preferring landscape (the full sensor width).
static AVCaptureDeviceFormat *best_format(AVCaptureDevice *d) {
    AVCaptureDeviceFormat *best = nil; long area = 0;
    for (AVCaptureDeviceFormat *f in d.formats) {
        CMVideoDimensions v = CMVideoFormatDescriptionGetDimensions(f.formatDescription);
        // Landscape only: square/portrait modes are crops of the sensor.
        long a = v.width > v.height ? (long)v.width * v.height : 0;
        if (a > area) { area = a; best = f; }
    }
    return best;
}
void stop_camera(void) {
    ensure_init();
    Camera *old = camera;
    camera = nil;
    if (old) {
        @synchronized (old) { old.frame = nil; }
        stop_session_async(old);
    }
}
void start_camera(int i) {
    ensure_init();
    stop_camera();
    Camera *next = [Camera new];
    camera = next;
    if (i < 0 || i >= (int)devices.count) {
        next.error = @"No camera was found. Connect a camera and try again.";
        return;
    }
    AVCaptureDevice *device = devices[i];
    next.deviceID = device.uniqueID;
    // Center Stage crops and pans the sensor; the scanner wants every pixel.
    if (@available(macOS 12.3, *)) {
        AVCaptureDevice.centerStageControlMode = AVCaptureCenterStageControlModeApp;
        AVCaptureDevice.centerStageEnabled = NO;
    }
    [AVCaptureDevice requestAccessForMediaType:AVMediaTypeVideo completionHandler:^(BOOL granted) {
        dispatch_async(dispatch_get_main_queue(), ^{
            if (camera != next) return;
            if (!granted) {
                next.error = @"Allow Desk Scanner in System Settings → Privacy & Security → Camera, then retry.";
                return;
            }
            dispatch_async(queue, ^{
                NSError *error = nil;
                AVCaptureDeviceInput *input = [AVCaptureDeviceInput deviceInputWithDevice:device error:&error];
                AVCaptureSession *session = [AVCaptureSession new];
                AVCaptureVideoDataOutput *output = [AVCaptureVideoDataOutput new];
                output.alwaysDiscardsLateVideoFrames = YES;
                [output setSampleBufferDelegate:next queue:dispatch_queue_create("desk.frames", DISPATCH_QUEUE_SERIAL)];
                if (!input || ![session canAddInput:input]) {
                    next.error = error.localizedDescription ?: @"The camera is unavailable. Check your camera connection.";
                    return;
                }
                [session addInput:input];
                if (![session canAddOutput:output]) {
                    next.error = @"Cannot read video from this camera.";
                    return;
                }
                [session addOutput:output];
                BOOL locked = NO;
                AVCaptureDeviceFormat *format = best_format(device);
                // On macOS, setting activeFormat makes the session follow the
                // device format instead of a preset.
                if (format && [device lockForConfiguration:nil]) {
                    [session beginConfiguration];
                    device.activeFormat = format;
                    CMVideoDimensions v = CMVideoFormatDescriptionGetDimensions(format.formatDescription);
                    output.videoSettings = @{
                        (id)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32BGRA),
                        (id)kCVPixelBufferWidthKey: @(v.width),
                        (id)kCVPixelBufferHeightKey: @(v.height)};
                    [session commitConfiguration];
                    locked = YES; // hold the lock across startRunning so the format sticks
                } else if ([session canSetSessionPreset:AVCaptureSessionPresetHigh])
                    session.sessionPreset = AVCaptureSessionPresetHigh;
                next.session = session;
                next.lastActivity = NSProcessInfo.processInfo.systemUptime;
                [session startRunning];
                if (locked) [device unlockForConfiguration];
                if (!session.running) next.error = @"Could not start the camera. Reconnect the camera and retry.";
            });
        });
    }];
}
const char *camera_error(void) {
    if (!camera) return NULL;
    if (!camera.error && camera.lastActivity > 0 &&
        NSProcessInfo.processInfo.systemUptime - camera.lastActivity > 12) {
        return "The camera stopped sending frames. Check the camera connection and retry.";
    }
    return camera.error.UTF8String ?: NULL;
}
bool camera_permission_pending(void) {
    return [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeVideo]
        == AVAuthorizationStatusNotDetermined;
}
// Sequence of the newest delivered frame (0 = none yet). Monotonic per run.
unsigned long long latest_frame_seq(void) {
    if (!camera) return 0;
    @synchronized (camera) { return camera.frameSeq; }
}
// Presentation timestamp (seconds) of the newest frame; 0 when unknown/none.
double latest_frame_stamp(void) {
    if (!camera) return 0;
    @synchronized (camera) { return camera.frameStamp; }
}

// Longest-side limits in pixels. kMaxImageSide is the shared safety cap
// for every full-resolution path (photo import, editing, PDF embedding):
// originals are preserved up to this size and never upscaled past it.
// kAnalysisMaxSide bounds the smaller copies handed to Vision (document
// detection and OCR). Vision reports normalized coordinates, so an
// analysis image can be much smaller than the page it describes without
// moving any detected corner or recognized word -- and the caller's
// full-resolution image is never the thing being scaled.
static const int kMaxImageSide = 8192;
static const int kAnalysisMaxSide = 2048;
// Sanity ceiling for render() extents: deliberately far above
// kMaxImageSide so a capped image can still be scaled down into the
// limit; it only rejects degenerate or unbounded CIImage extents.
static const CGFloat kRenderCeiling = 32768;

static CGImageRef render(CIImage *image, int limit) {
    if (!image) return NULL;
    CGRect r = image.extent;
    CGFloat side = MAX(r.size.width, r.size.height);
    if (!isfinite(side) || side < 1 || side > kRenderCeiling) return NULL;
    if (limit && side > limit) {
        CGFloat scale = limit / side;
        image = [image imageByApplyingTransform:CGAffineTransformMakeScale(scale, scale)];
    }
    return [context createCGImage:image fromRect:image.extent];
}
// Vision-sized copy of `image`: a retained copy of the image itself when
// it already fits the analysis bound, otherwise a CIContext downscale.
// Caller owns the +1 result and must CGImageRelease it.
static CGImageRef analysis_image(CGImageRef image) {
    if (!image) return NULL;
    CGFloat side = MAX(CGImageGetWidth(image), CGImageGetHeight(image));
    if (side <= kAnalysisMaxSide) { CGImageRetain(image); return image; }
    CGFloat scale = kAnalysisMaxSide / side;
    CIImage *scaled = [[CIImage imageWithCGImage:image]
        imageByApplyingTransform:CGAffineTransformMakeScale(scale, scale)];
    return [context createCGImage:scaled fromRect:CGRectIntegral(scaled.extent)];
}
// Non-destructive: renders a snapshot of the newest frame without consuming
// it, so the preview loop can never starve a following capture. Returns NULL
// when no frame has arrived yet.
CGImageRef peek_frame(void) {
    @autoreleasepool {
        if (!camera) return NULL;
        id buffer;
        @synchronized (camera) { buffer = camera.frame; }
        if (!buffer) return NULL;
        return render([CIImage imageWithCVPixelBuffer:(__bridge CVPixelBufferRef)buffer], 0);
    }
}
// Destructive take for capture: returns the newest frame and clears the slot
// only when it still holds that same buffer (a newer frame arriving during
// rendering is kept). Returns NULL when no frame is available.
CGImageRef take_frame(void) {
    @autoreleasepool {
        if (!camera) return NULL;
        id buffer;
        @synchronized (camera) { buffer = camera.frame; }
        if (!buffer) return NULL;
        CGImageRef image = render([CIImage imageWithCVPixelBuffer:(__bridge CVPixelBufferRef)buffer], 0);
        @synchronized (camera) {
            if (camera.frame == buffer) camera.frame = nil;
        }
        return image;
    }
}
CGImageRef read_image(const char *path) {
    @autoreleasepool {
        NSURL *url = [NSURL fileURLWithPath:[NSString stringWithUTF8String:path]];
        CGImageSourceRef source = CGImageSourceCreateWithURL((__bridge CFURLRef)url, NULL);
        if (!source) return NULL;
        // Thumbnail-with-transform applies EXIF orientation and caps the
        // longest side at the shared safety limit. Smaller images pass
        // through at native size: thumbnails never upscale.
        NSDictionary *options = @{(id)kCGImageSourceCreateThumbnailFromImageAlways:@YES,
            (id)kCGImageSourceCreateThumbnailWithTransform:@YES,
            (id)kCGImageSourceThumbnailMaxPixelSize:@(kMaxImageSide)};
        CGImageRef result = CGImageSourceCreateThumbnailAtIndex(source,0,(__bridge CFDictionaryRef)options);
        CFRelease(source);
        return result;
    }
}
bool detect(CGImageRef image, float *xy) {
    @autoreleasepool {
        if (!image) return false;
        // Detection runs on the bounded analysis copy; the normalized
        // result is resolution-independent and the caller's full image
        // (kept for the crop render in process_page) is never scaled.
        CGImageRef analysis = analysis_image(image);
        if (!analysis) return false;
        VNDetectDocumentSegmentationRequest *request = [VNDetectDocumentSegmentationRequest new];
        VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithCGImage:analysis options:@{}];
        BOOL ok = [handler performRequests:@[request] error:nil];
        CGImageRelease(analysis);
        if (!ok) return false;
        VNRectangleObservation *rect = request.results.firstObject;
        if (!rect || rect.confidence < 0.5) return false;
        CGPoint points[] = {rect.topLeft,rect.topRight,rect.bottomRight,rect.bottomLeft};
        for (int i=0;i<4;i++) {
            xy[2*i] = points[i].x;
            xy[2*i+1] = 1-points[i].y;
        }
        return true;
    }
}
// Document enhancement (1 color doc, 2 grayscale doc, 3 black & white):
// upscale -> denoise -> divide by an estimate of the bare paper (removes
// shadows and uneven light, paper becomes white) -> levels -> sharpen,
// and for B&W an Otsu threshold on the flattened page.
static CIImage *enhance_document(CIImage *page, int mode) {
    CGRect r = page.extent;
    CGFloat shortSide = MIN(r.size.width, r.size.height);
    CGFloat up = shortSide < 2400 ? MIN(2.0, 2400 / shortSide) : 1.0;
    CIImage *img = page;
    if (up > 1.01) img = [img imageByApplyingFilter:@"CILanczosScaleTransform"
        withInputParameters:@{kCIInputScaleKey:@(up), kCIInputAspectRatioKey:@1}];
    img = [img imageByApplyingFilter:@"CINoiseReduction"
        withInputParameters:@{@"inputNoiseLevel":@0.02, @"inputSharpness":@0.4}];
    CGRect ext = CGRectIntegral(img.extent);
    img = [img imageByCroppingToRect:ext];
    CGFloat S = MIN(ext.size.width, ext.size.height);
    // Paper estimate at 1/4 scale: dilate (erases ink), then blur.
    CGFloat q = 0.25;
    CIImage *bg = [img imageByApplyingTransform:CGAffineTransformMakeScale(q, q)];
    bg = [bg imageByApplyingFilter:@"CIMorphologyMaximum"
        withInputParameters:@{kCIInputRadiusKey:@(MAX(2, 0.012 * S * q))}];
    bg = [[bg imageByClampingToExtent] imageByApplyingGaussianBlurWithSigma:MAX(3, 0.03 * S * q)];
    bg = [[bg imageByApplyingTransform:CGAffineTransformMakeScale(1/q, 1/q)] imageByCroppingToRect:ext];
    // CIDivideBlendMode = background / input  ->  page / paper.
    img = [bg imageByApplyingFilter:@"CIDivideBlendMode"
        withInputParameters:@{kCIInputBackgroundImageKey:img}];
    img = [img imageByCroppingToRect:ext];
    if (mode >= 2) img = [img imageByApplyingFilter:@"CIColorControls"
        withInputParameters:@{kCIInputSaturationKey:@0}];
    if (mode == 3) {
        img = [img imageByApplyingFilter:@"CIColorThresholdOtsu"];
        return [img imageByCroppingToRect:ext];
    }
    // Levels: paper to pure white, ink deeper; color mode keeps stamps vivid.
    img = [img imageByApplyingFilter:@"CIColorMatrix" withInputParameters:@{
        @"inputRVector":[CIVector vectorWithX:1.12 Y:0 Z:0 W:0],
        @"inputGVector":[CIVector vectorWithX:0 Y:1.12 Z:0 W:0],
        @"inputBVector":[CIVector vectorWithX:0 Y:0 Z:1.12 W:0],
        @"inputAVector":[CIVector vectorWithX:0 Y:0 Z:0 W:1],
        @"inputBiasVector":[CIVector vectorWithX:-0.08 Y:-0.08 Z:-0.08 W:0]}];
    img = [img imageByApplyingFilter:@"CIToneCurve" withInputParameters:@{
        @"inputPoint0":[CIVector vectorWithX:0 Y:0], @"inputPoint1":[CIVector vectorWithX:0.3 Y:0.18],
        @"inputPoint2":[CIVector vectorWithX:0.6 Y:0.6], @"inputPoint3":[CIVector vectorWithX:0.85 Y:0.97],
        @"inputPoint4":[CIVector vectorWithX:1 Y:1]}];
    if (mode == 1) img = [img imageByApplyingFilter:@"CIVibrance" withInputParameters:@{@"inputAmount":@0.4}];
    img = [img imageByApplyingFilter:@"CIUnsharpMask"
        withInputParameters:@{kCIInputRadiusKey:@(MAX(1.5, 0.0012 * S)), kCIInputIntensityKey:@0.6}];
    return [img imageByCroppingToRect:ext];
}

CGImageRef process_page(CGImageRef image, const float *xy, int rotation, int mode) {
    @autoreleasepool {
        CIImage *page = [CIImage imageWithCGImage:image];
        if (xy) {
            NSArray *keys = @[@"inputTopLeft",@"inputTopRight",@"inputBottomRight",@"inputBottomLeft"];
            NSMutableDictionary *params = [NSMutableDictionary new];
            for (int i=0;i<4;i++) {
                params[keys[i]] = [CIVector vectorWithX:xy[2*i]*CGImageGetWidth(image)
                    Y:(1-xy[2*i+1])*CGImageGetHeight(image)];
            }
            page = [page imageByApplyingFilter:@"CIPerspectiveCorrection" withInputParameters:params];
        }
        if (mode) page = enhance_document(page, mode);
        int orientations[] = {1,6,3,8};
        int quarter = ((rotation % 4) + 4) % 4;
        return render([page imageByApplyingOrientation:orientations[quarter]], kMaxImageSide);
    }
}
bool pixels(CGImageRef image, unsigned char *dest, int w, int h) {
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef bitmap = CGBitmapContextCreate(dest,w,h,8,4*w,space,(CGBitmapInfo)kCGImageAlphaPremultipliedLast);
    CGColorSpaceRelease(space);
    if (!bitmap) return false;
    CGContextSetRGBFillColor(bitmap,1,1,1,1);
    CGContextFillRect(bitmap, CGRectMake(0,0,w,h));
    CGContextDrawImage(bitmap, CGRectMake(0,0,w,h),image);
    CGContextRelease(bitmap);
    return true;
}
void jpeg(CGImageRef image, void *dest, void (*copy)(void *, const void *, size_t)) {
    @autoreleasepool {
        // High-quality encode: the embedded JPEG is the archival record,
        // so at up to 8192px compression must not become the limit.
        NSData *data = [context JPEGRepresentationOfImage:[CIImage imageWithCGImage:image]
            colorSpace:NSColorSpace.sRGBColorSpace.CGColorSpace
            options:@{(id)kCGImageDestinationLossyCompressionQuality:@0.95}];
        if (data.length) copy(dest,data.bytes,data.length);
    }
}
// Inspect the very same JPEG bytes embedded in the PDF.
CGImageRef review_jpeg(const void *bytes, size_t len) {
    @autoreleasepool {
        NSData *data = [NSData dataWithBytes:bytes length:len];
        CGImageSourceRef source = CGImageSourceCreateWithData((__bridge CFDataRef)data, NULL);
        if (!source) return NULL;
        CGImageRef image = CGImageSourceCreateImageAtIndex(source, 0, NULL);
        CFRelease(source);
        return image;
    }
}
bool write_pdf(const char *path, const void *bytes, size_t len) {
    @autoreleasepool {
        NSData *data = [NSData dataWithBytesNoCopy:(void *)bytes length:len freeWhenDone:NO];
        return [data writeToFile:[NSString stringWithUTF8String:path] atomically:YES];
    }
}
void choose_files(bool save, void *dest, void (*add)(void *, const char *)) {
    @autoreleasepool {
        if (save) {
            NSSavePanel *panel = [NSSavePanel savePanel];
            panel.allowedContentTypes = @[UTTypePDF];
            panel.nameFieldStringValue = @"Scan.pdf";
            if ([panel runModal] == NSModalResponseOK) add(dest,panel.URL.fileSystemRepresentation);
        } else {
            NSOpenPanel *panel = [NSOpenPanel openPanel];
            panel.allowedContentTypes = @[UTTypeJPEG,UTTypePNG,UTTypeHEIC,UTTypeTIFF];
            panel.allowsMultipleSelection = YES;
            if ([panel runModal] == NSModalResponseOK)
                for (NSURL *url in panel.URLs) add(dest,url.fileSystemRepresentation);
        }
    }
}

// ---------------------------------------------------------------------------
// Offline OCR bridge (append-only; used by document.rs at PDF export).
//
// Recognizes text in a JPEG byte buffer with Apple Vision and streams the
// results back word-by-word through a caller callback. For each word it
// reports, in the image's normalized Vision coordinates (origin bottom-left,
// y up, each component in 0..1):
//   rect  -- the word's bounding box (x, y, width, height)
//   angle -- the word-line rotation in degrees, counterclockwise positive
//            (0 = horizontal left-to-right; text read bottom-to-top is +90)
//   text  -- the recognized string as UTF-8 (NUL-terminated)
//   conf  -- 0..1 recognition confidence
//
// The callback returns false to stop early. Any failure (undecodable
// bytes, Vision error, no languages available) simply yields zero words:
// export falls back to a plain image-only page.
// ---------------------------------------------------------------------------

// Runs text recognition on a decoded image and streams each result back
// through the caller's callback, mirroring the jpeg() copy-callback pattern
// above. Vision reports observations in order; the caller decides how to
// place them. Returns false when the callback asks to stop early, true
// when every result was delivered (including the zero-result case).
static bool ocr_deliver(void *dest,
                        bool (*add)(void *, const float *, float, const char *, float),
                        VNRecognizeTextRequest *request) {
    for (VNRecognizedTextObservation *obs in request.results) {
        NSArray<VNRecognizedText *> *cands = [obs topCandidates:1];
        if (!cands.count) continue;
        VNRecognizedText *text = cands.firstObject;
        if (text.confidence < 0.3f) continue;
        // Vision coordinates are normalized with origin at the bottom-left,
        // y pointing up. The rectangle observation's corners carry any
        // line rotation (e.g. vertical text reads bottom-to-top at +90
        // degrees); the baseline bottomLeft->bottomRight gives the angle
        // so the caller can rotate its text to match.
        CGPoint bl = obs.bottomLeft, br = obs.bottomRight;
        float angle = (float)(atan2(br.y - bl.y, br.x - bl.x) * 180.0 / M_PI);
        CGRect box = obs.boundingBox;
        float rect[4] = {(float)box.origin.x, (float)box.origin.y,
                         (float)box.size.width, (float)box.size.height};
        // Strings are borrowed under ARC and copied by the callback before
        // this pool drains, same contract as jpeg()'s copy callback.
        const char *utf8 = text.string.UTF8String;
        if (!add(dest, rect, angle, utf8 ? utf8 : "", text.confidence)) return false;
    }
    return true;
}

bool ocr_jpeg(const unsigned char *jpegBytes, size_t jpegLen, void *dest,
              bool (*add)(void *, const float *, float, const char *, float)) {
    @autoreleasepool {
        if (!jpegBytes || jpegLen == 0 || !add) return false;
        NSData *data = [NSData dataWithBytesNoCopy:(void *)jpegBytes length:jpegLen freeWhenDone:NO];
        if (!data.length) return false;
        CGImageSourceRef source = CGImageSourceCreateWithData((__bridge CFDataRef)data, NULL);
        if (!source) return false;
        // Decode at the bounded analysis size instead of materializing
        // the full raster just to recognize text. Vision boxes are
        // normalized 0..1, so they still map onto the full-resolution
        // page the caller embeds; the embedded image is untouched.
        NSDictionary *options = @{(id)kCGImageSourceCreateThumbnailFromImageAlways:@YES,
            (id)kCGImageSourceCreateThumbnailWithTransform:@YES,
            (id)kCGImageSourceThumbnailMaxPixelSize:@(kAnalysisMaxSide)};
        CGImageRef image = CGImageSourceCreateThumbnailAtIndex(source, 0, (__bridge CFDictionaryRef)options);
        if (!image) {
            CGImageRef full = CGImageSourceCreateImageAtIndex(source, 0, NULL);
            image = analysis_image(full);
            if (full) CGImageRelease(full);
        }
        CFRelease(source);
        if (!image) return false;

        // Accurate recognition with language correction; the Latin-script
        // set covers English plus common European names (accents included).
        VNRecognizeTextRequest *request = [VNRecognizeTextRequest new];
        request.recognitionLevel = VNRequestTextRecognitionLevelAccurate;
        request.recognitionLanguages = @[@"en-US", @"de-DE", @"fr-FR", @"es-ES", @"it-IT", @"pt-BR"];
        request.usesLanguageCorrection = YES;
        VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithCGImage:image options:@{}];
        BOOL ok = [handler performRequests:@[request] error:nil];
        CGImageRelease(image);
        if (!ok) return false;
        return ocr_deliver(dest, add, request);
    }
}

// True when another app (e.g. Apple's Desk View, FaceTime) shares the
// running camera, which forces a cropped shared format.
bool camera_shared(void) {
    if (!camera.deviceID) return false;
    AVCaptureDevice *d = [AVCaptureDevice deviceWithUniqueID:camera.deviceID];
    return d.inUseByAnotherApplication;
}

// ---------------------------------------------------------------------------
// Live page outline: document segmentation on a small copy of the frame,
// off the capture and UI threads, ~8 Hz, dropping frames while busy.
// Corners are smoothed (EMA) and a "steady" counter gates the ready state.
// ---------------------------------------------------------------------------
static dispatch_queue_t live_queue;
static volatile int live_busy;
static double live_last;
static float live_pts[8];
static int live_have, live_steady;
static double live_ratio;
static double live_seen;

static void live_store(const float *raw, double w, double h) {
    @synchronized ([NSNull null]) {
        float diag = 0, jump = 0;
        if (live_have) for (int i = 0; i < 4; i++) {
            float dx = raw[2*i] - live_pts[2*i], dy = raw[2*i+1] - live_pts[2*i+1];
            jump = fmaxf(jump, sqrtf(dx*dx + dy*dy));
        }
        diag = 1.414f;
        static float pending[8]; static int pending_n;
        if (live_have && jump > 0.05f * diag && NSProcessInfo.processInfo.systemUptime - live_seen < 0.6) {
            // Different outline: accept only if it repeats (kills one-off misfires).
            float pj = 0;
            for (int i = 0; i < 8; i++) pj = fmaxf(pj, fabsf(raw[i] - pending[i]));
            if (pending_n == 0 || pj > 0.05f) { memcpy(pending, raw, sizeof pending); pending_n = 1; return; }
            memcpy(live_pts, raw, sizeof live_pts); pending_n = 0; live_steady = 0;
        } else if (!live_have || jump > 0.05f * diag) {
            memcpy(live_pts, raw, sizeof live_pts);
            live_steady = 0;
        } else {
            for (int i = 0; i < 8; i++) live_pts[i] = 0.6f * live_pts[i] + 0.4f * raw[i];
            live_steady = jump < 0.015f * diag ? live_steady + 1 : 0;
        }
        live_have = 1;
        live_seen = NSProcessInfo.processInfo.systemUptime;
        // Approximate flattened aspect: mean of opposite sides in pixels.
        #define L(a,b) hypot((live_pts[2*(a)]-live_pts[2*(b)])*w, (live_pts[2*(a)+1]-live_pts[2*(b)+1])*h)
        double top = L(0,1), bottom = L(3,2), left = L(0,3), right = L(1,2);
        double sw = (top + bottom) / 2, sh = (left + right) / 2;
        live_ratio = MAX(sw, sh) / MAX(1.0, MIN(sw, sh));
        #undef L
    }
}

// Plausibility score for a page outline (0 = reject). Rejects twisted or
// over-skewed quads (room corners, desk edges), wrong paper proportions,
// tiny or frame-filling shapes; prefers continuity with the last outline.
static double quad_score(const float *q, double w, double h, double conf) {
    double X[4], Y[4];
    for (int i = 0; i < 4; i++) { X[i] = q[2*i] * w; Y[i] = q[2*i+1] * h; }
    double area = 0, minAng = 180, maxAng = 0;
    for (int i = 0; i < 4; i++) {
        int j = (i + 1) % 4, k = (i + 3) % 4;
        area += X[i] * Y[j] - X[j] * Y[i];
        double ax = X[j] - X[i], ay = Y[j] - Y[i], bx = X[k] - X[i], by = Y[k] - Y[i];
        double c = (ax*bx + ay*by) / MAX(1e-6, hypot(ax, ay) * hypot(bx, by));
        double ang = acos(fmax(-1, fmin(1, c))) * 180 / M_PI;
        minAng = fmin(minAng, ang); maxAng = fmax(maxAng, ang);
    }
    area = fabs(area) / 2 / (w * h);
    if (area < 0.06 || area > 0.92) return 0;
    if (minAng < 55 || maxAng > 125) return 0;          // skew threshold
    // Opposite sides should be roughly parallel-ish in length (perspective
    // from a tilted lid shortens the far edge, but not by more than ~45%).
    double s[4];
    for (int i = 0; i < 4; i++) s[i] = hypot(X[(i+1)%4] - X[i], Y[(i+1)%4] - Y[i]);
    if (fmin(s[0], s[2]) / fmax(s[0], s[2]) < 0.55 || fmin(s[1], s[3]) / fmax(s[1], s[3]) < 0.55) return 0;
    double ratio = fmax(s[0] + s[2], s[1] + s[3]) / fmax(1, fmin(s[0] + s[2], s[1] + s[3]));
    if (ratio < 1.12 || ratio > 1.8) return 0;           // Letter/A4/8.5x13, either orientation
    int border = 0;
    for (int i = 0; i < 4; i++)
        if (q[2*i] < 0.01 || q[2*i] > 0.99 || q[2*i+1] < 0.01 || q[2*i+1] > 0.99) border++;
    if (border >= 2) return 0;                           // runs off-frame: probably a wall/desk
    double best = 1e9;
    const double sizes[] = {1.294, 1.414, 1.529};
    for (int i = 0; i < 3; i++) best = fmin(best, fabs(ratio - sizes[i]) / sizes[i]);
    double score = conf + area + (0.25 - fmin(0.25, best));
    if (live_have) {                                     // continuity bonus
        double d = 0;
        for (int i = 0; i < 8; i++) d = fmax(d, fabs(q[i] - live_pts[i]));
        score += d < 0.04 ? 0.6 : d < 0.1 ? 0.2 : 0;
    }
    return score;
}

void live_detect_submit(CVPixelBufferRef buffer) {
    double now = NSProcessInfo.processInfo.systemUptime;
    if (live_busy || now - live_last < 0.12) return;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ live_queue = dispatch_queue_create("desk.live", DISPATCH_QUEUE_SERIAL); });
    live_busy = 1; live_last = now;
    CVPixelBufferRetain(buffer);
    dispatch_async(live_queue, ^{
        @autoreleasepool {
            CIImage *img = [CIImage imageWithCVPixelBuffer:buffer];
            double w = img.extent.size.width, h = img.extent.size.height;
            CGFloat scale = 640.0 / MAX(w, h);
            img = [img imageByApplyingTransform:CGAffineTransformMakeScale(scale, scale)];
            VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithCIImage:img options:@{}];
            VNDetectDocumentSegmentationRequest *seg = [VNDetectDocumentSegmentationRequest new];
            VNDetectRectanglesRequest *rect = [VNDetectRectanglesRequest new];
            rect.minimumAspectRatio = 0.45; rect.maximumAspectRatio = 1.0;
            rect.minimumSize = 0.2; rect.quadratureTolerance = 25;
            rect.minimumConfidence = 0.4; rect.maximumObservations = 6;
            [handler performRequests:@[seg, rect] error:nil];
            NSMutableArray<VNRectangleObservation *> *cands = [NSMutableArray array];
            if (seg.results) [cands addObjectsFromArray:seg.results];
            if (rect.results) [cands addObjectsFromArray:rect.results];
            float bestRaw[8]; double bestScore = -1;
            for (VNRectangleObservation *o in cands) {
                CGPoint p[] = {o.topLeft, o.topRight, o.bottomRight, o.bottomLeft};
                float raw[8];
                for (int i = 0; i < 4; i++) { raw[2*i] = p[i].x; raw[2*i+1] = 1 - p[i].y; }
                double score = quad_score(raw, w, h, o.confidence);
                if (score > bestScore) { bestScore = score; memcpy(bestRaw, raw, sizeof raw); }
            }
            if (bestScore > 0) live_store(bestRaw, w, h);
            CVPixelBufferRelease(buffer);
            live_busy = 0;
        }
    });
}

// Latest smoothed outline. Returns 0 when nothing recent was found;
// otherwise fills pts (TL,TR,BR,BL, y down), steady count and aspect.
int live_outline(float *pts, int *steady, double *ratio) {
    @synchronized ([NSNull null]) {
        if (!live_have || NSProcessInfo.processInfo.systemUptime - live_seen > 0.6) return 0;
        memcpy(pts, live_pts, sizeof live_pts);
        *steady = live_steady; *ratio = live_ratio;
        return 1;
    }
}
