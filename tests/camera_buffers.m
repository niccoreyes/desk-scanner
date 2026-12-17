// Standalone integration check. No physical input or permission request.
#import "../native.m"
#include <assert.h>

static void deliver(int frameNumber) {
    CVPixelBufferRef buffer = NULL;
    assert(CVPixelBufferCreate(NULL, 64, 48, kCVPixelFormatType_32BGRA,
        (__bridge CFDictionaryRef)@{(id)kCVPixelBufferIOSurfacePropertiesKey:@{}},
        &buffer) == kCVReturnSuccess);
    CVPixelBufferLockBaseAddress(buffer, 0);
    memset(CVPixelBufferGetBaseAddress(buffer), 255, CVPixelBufferGetDataSize(buffer));
    CVPixelBufferUnlockBaseAddress(buffer, 0);
    CMVideoFormatDescriptionRef format = NULL;
    assert(CMVideoFormatDescriptionCreateForImageBuffer(NULL, buffer, &format) == noErr);
    CMSampleTimingInfo timing = {CMTimeMake(1,30),CMTimeMake(frameNumber,30),kCMTimeInvalid};
    CMSampleBufferRef sample = NULL;
    assert(CMSampleBufferCreateReadyWithImageBuffer(NULL,buffer,format,&timing,&sample) == noErr);
    [camera receiveSample:sample];
    CFRelease(sample);
    CFRelease(format);
    CFRelease(buffer);
}

int main(void) {
    @autoreleasepool {
        ensure_init();
        devices = @[];
        start_camera(0);
        assert(camera_error() && !peek_frame() && !take_frame());
        stop_camera();
        camera = [Camera new];
        for (int i=1; i<=3; ++i) {
            deliver(i);
            assert(latest_frame_seq() == i && latest_frame_stamp() > 0);
            CGImageRef preview = peek_frame(), second = peek_frame(), captured = take_frame();
            assert(preview && second && captured);
            assert(CGImageGetWidth(captured)==64 && CGImageGetHeight(captured)==48);
            assert(!take_frame() && !peek_frame());
            CGImageRelease(preview);
            CGImageRelease(second);
            CGImageRelease(captured);
        }
        deliver(4);
        stop_camera();
        assert(!peek_frame() && !take_frame() && latest_frame_seq()==0);
        puts("PASS: no device, repeated previews, single capture, next frame, stop");
    }
}
