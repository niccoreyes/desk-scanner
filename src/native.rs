use std::{ffi::{CStr,CString,c_char,c_double,c_ulonglong,c_void},ptr::NonNull};
use eframe::egui::{ColorImage,Context,TextureHandle};
use crate::Quad;
type Raw = *mut c_void;
unsafe extern "C" {
    fn discover()->i32;
    fn device_name(i:i32)->*const c_char;
    fn start_camera(i:i32);
    fn stop_camera();
    fn camera_error()->*const c_char;
    fn camera_permission_pending()->bool;
    fn camera_shared()->bool;
    fn live_outline(pts:*mut f32,steady:*mut i32,ratio:*mut f64)->i32;
    fn latest_frame_seq()->c_ulonglong;
    fn latest_frame_stamp()->c_double;
    fn peek_frame()->Raw;
    fn take_frame()->Raw;
    fn review_jpeg(bytes:*const u8,len:usize)->Raw;
    fn read_image(path:*const c_char)->Raw;
    fn detect(image:Raw,points:*mut f32)->bool;
    fn process_page(image:Raw, points:*const f32, rotation:i32, mode:i32)->Raw;
    fn CGImageRelease(image:Raw);
    fn CGImageGetWidth(image:Raw)->usize;
    fn CGImageGetHeight(image:Raw)->usize;
    fn pixels(image:Raw,dest:*mut u8,w:i32,h:i32)->bool;
    fn jpeg(image:Raw,dest:Raw,copy:extern "C" fn(Raw,*const u8,usize));
    fn choose_files(save:bool,dest:Raw,add:extern "C" fn(Raw,*const c_char));
    fn write_pdf(path:*const c_char,data:*const u8,len:usize)->bool;
    // Quit proxy (quit.m): routes Cmd-Q through egui's root close guard.
    fn desk_scanner_install_quit_proxy();
    fn install_photo_import();
    fn show_photo_import();
    fn take_imported_photo() -> Raw;
    fn photo_import_error() -> *const c_char;
}

// All calls are made from the application thread. Returned strings and
// callback buffers are copied before their Objective-C owners are released.

// ---------------------------------------------------------------------------
// Fresh-frame gate (pure logic, unit-tested without a camera)
// ---------------------------------------------------------------------------

/// A frame sequence is fresh only after the previous capture boundary:
/// strictly newer than the last consumed sequence, and never sequence 0
/// (meaning "no frame yet").
pub fn frame_is_newer(seq: u64, last_consumed: u64) -> bool {
    seq > 0 && seq > last_consumed
}

/// A frame is capturable only when it is newer than the last consumed frame
/// and its presentation timestamp is strictly later than the last consumed
/// timestamp (when both sides actually carry a timestamp; unknown stamps
/// defer to the sequence check alone).
pub fn capture_is_fresh(
    seq: u64,
    stamp: f64,
    last_consumed_seq: u64,
    last_consumed_stamp: f64,
) -> bool {
    if !frame_is_newer(seq, last_consumed_seq) {
        return false;
    }
    if stamp > 0.0 && last_consumed_stamp > 0.0 {
        return stamp > last_consumed_stamp;
    }
    true
}

/// How long a still-delivering device may go between frames before its
/// frames stop looking fresh (missed frames: startup, disconnect).
pub const FRAME_STALE_AFTER_MS: u64 = 750;

/// True when `last_seen_ms` is older than the staleness window relative to
/// `now_ms`. A device that never delivered (`last_seen_ms == None`) is stale.
pub fn frame_is_stale(last_seen_ms: Option<u64>, now_ms: u64) -> bool {
    match last_seen_ms {
        None => true,
        Some(t) => now_ms.saturating_sub(t) > FRAME_STALE_AFTER_MS,
    }
}

/// Clamp a device index into range. `None` when there are no devices.
pub fn clamp_device_index(length: usize, index: usize) -> Option<usize> {
    if length == 0 {
        None
    } else {
        Some(index.min(length - 1))
    }
}

// ---------------------------------------------------------------------------
// Native camera calls
// ---------------------------------------------------------------------------

pub fn cameras()->Vec<String>{
    unsafe{(0..discover()).map(|i|{
        let ptr=device_name(i);
        if ptr.is_null() { String::new() } else { CStr::from_ptr(ptr).to_string_lossy().into_owned() }
    }).collect()}
}
pub fn start(i:usize){
    // Use the same device snapshot as the picker. Native start checks
    // its bounds and reports a missing camera through camera_error.
    unsafe{start_camera(i32::try_from(i).unwrap_or(-1))}
}
pub fn stop(){unsafe{stop_camera()}}
pub fn shared()->bool{unsafe{camera_shared()}}
pub fn permission_pending()->bool{unsafe{camera_permission_pending()}}

/// Monotonic sequence of the newest delivered frame (0 = none yet).
pub fn latest_seq()->u64{unsafe{latest_frame_seq() as u64}}
/// Presentation timestamp (seconds) of the newest frame; 0 when unknown.
pub fn latest_stamp()->f64{unsafe{latest_frame_stamp()}}
pub fn error()->Option<String>{unsafe{
    let msg=camera_error();
    (!msg.is_null()).then(||CStr::from_ptr(msg).to_string_lossy().into_owned())
}}
pub fn files(save:bool)->Vec<CString>{
    extern "C" fn add(dest:Raw,path:*const c_char){
        unsafe{(*(dest as *mut Vec<CString>)).push(CStr::from_ptr(path).to_owned())}
    }
    let mut result=Vec::new();
    unsafe{choose_files(save, (&raw mut result).cast(),add)}
    result
}
pub fn save(path:&CStr,data:&[u8])->bool{unsafe{write_pdf(path.as_ptr(),data.as_ptr(),data.len())}}

pub fn install_quit_proxy() { unsafe { desk_scanner_install_quit_proxy() } }
pub fn install_photo_menu() { unsafe { install_photo_import() } }
pub fn request_photo() { unsafe { show_photo_import() } }
pub fn incoming_photo() -> Result<Option<Image>,String> {
    unsafe {
        let message = photo_import_error();
        if !message.is_null() {
            return Err(CStr::from_ptr(message).to_string_lossy().into_owned());
        }
        Ok(NonNull::new(take_imported_photo()).map(Image))
    }
}

// Each image owns one +1 CGImageRef.
pub struct Image(NonNull<c_void>);
impl Drop for Image{fn drop(&mut self){unsafe{CGImageRelease(self.0.as_ptr())}}}
impl Image{
    /// Non-destructive snapshot of the newest frame. The frame stays
    /// available for a later capture, so preview polling can never starve
    /// the shutter.
    pub fn peek()->Option<Self>{NonNull::new(unsafe{peek_frame()}).map(Self)}
    /// Destructive take for capture: returns the newest frame and clears the
    /// slot unless a newer frame arrived meanwhile.
    pub fn take()->Option<Self>{NonNull::new(unsafe{take_frame()}).map(Self)}
    pub fn review(bytes:&[u8])->Option<Self>{
        NonNull::new(unsafe { review_jpeg(bytes.as_ptr(),bytes.len()) }).map(Self)
    }
    pub fn open(path:&CStr)->Option<Self>{NonNull::new(unsafe{read_image(path.as_ptr())}).map(Self)}
    pub fn size(&self)->[usize;2]{unsafe{[CGImageGetWidth(self.0.as_ptr()),CGImageGetHeight(self.0.as_ptr())]}}
    pub fn corners(&self)->Option<Quad>{
        let mut q=Quad::default();
        unsafe{detect(self.0.as_ptr(),q.0.as_mut_ptr().cast())}.then_some(q).filter(Quad::valid)
    }
    pub fn process(&self,q:Option<Quad>,rotation:u8,mode:u8)->Option<Self>{
        let xy=q.as_ref().map_or(std::ptr::null(),|v|v.0.as_ptr().cast());
        NonNull::new(unsafe{process_page(self.0.as_ptr(),xy,(rotation%4).into(),mode.into())}).map(Self)
    }
    pub fn texture(&self,ctx:&Context,limit:usize)->Option<TextureHandle>{
        let [w,h]=self.size();
        let scale=limit.max(w).max(h);
        let size=[(w*limit/scale).max(1),(h*limit/scale).max(1)];
        let mut rgba=vec![0;size[0]*size[1]*4];
        unsafe{pixels(self.0.as_ptr(),rgba.as_mut_ptr(),size[0] as i32,size[1] as i32)}
            .then(||ctx.load_texture("page",ColorImage::from_rgba_unmultiplied(size,&rgba),Default::default()))
    }
    pub fn encode(&self)->Option<Vec<u8>>{
        extern "C" fn copy(dest:Raw,bytes:*const u8,len:usize){
            unsafe{(*(dest as *mut Vec<u8>)).extend_from_slice(std::slice::from_raw_parts(bytes,len))}
        }
        let mut data=Vec::new();
        unsafe{jpeg(self.0.as_ptr(),(&raw mut data).cast(),copy)}
        (!data.is_empty()).then_some(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- fresh / stale frame gate (deterministic, no camera) -----------------

    #[test]
    fn sequence_zero_is_never_fresh() {
        assert!(!frame_is_newer(0, 0));
        assert!(!capture_is_fresh(0, 1.0, 0, 0.0));
    }

    #[test]
    fn first_frame_after_start_is_fresh() {
        assert!(frame_is_newer(1, 0));
        assert!(capture_is_fresh(1, 0.5, 0, 0.0));
    }

    #[test]
    fn same_frame_cannot_be_captured_twice() {
        // After consuming seq 3, the same seq 3 is no longer fresh.
        assert!(!capture_is_fresh(3, 1.0, 3, 1.0));
        assert!(!frame_is_newer(3, 3));
    }

    #[test]
    fn newer_frame_becomes_fresh_again() {
        assert!(capture_is_fresh(4, 1.04, 3, 1.0));
    }

    #[test]
    fn older_sequence_is_stale() {
        assert!(!capture_is_fresh(2, 0.9, 3, 1.0));
        assert!(!frame_is_newer(2, 3));
    }

    #[test]
    fn non_increasing_timestamp_is_stale_when_both_known() {
        assert!(!capture_is_fresh(5, 1.0, 4, 1.0));
        assert!(!capture_is_fresh(5, 0.99, 4, 1.0));
    }

    #[test]
    fn unknown_timestamp_defers_to_sequence() {
        // No stamp on either side: sequence alone decides.
        assert!(capture_is_fresh(5, 0.0, 4, 0.0));
        // Stamp only on the new frame.
        assert!(capture_is_fresh(5, 1.5, 4, 0.0));
        // Stamp only on the consumed frame.
        assert!(capture_is_fresh(5, 0.0, 4, 1.0));
    }

    #[test]
    fn staleness_window() {
        assert!(frame_is_stale(None, 1_000));
        assert!(!frame_is_stale(Some(1_000), 1_000));
        assert!(!frame_is_stale(Some(1_000), 1_000 + FRAME_STALE_AFTER_MS));
        assert!(frame_is_stale(
            Some(1_000),
            1_000 + FRAME_STALE_AFTER_MS + 1
        ));
    }

    // -- device index clamping / absent devices (no camera activation) ------

    #[test]
    fn clamp_with_no_devices() {
        assert_eq!(clamp_device_index(0, 0), None);
        assert_eq!(clamp_device_index(0, 5), None);
    }

    #[test]
    fn clamp_within_range() {
        assert_eq!(clamp_device_index(3, 0), Some(0));
        assert_eq!(clamp_device_index(3, 2), Some(2));
    }

    #[test]
    fn clamp_out_of_range_picks_last() {
        assert_eq!(clamp_device_index(3, 3), Some(2));
        assert_eq!(clamp_device_index(3, 99), Some(2));
        assert_eq!(clamp_device_index(1, 7), Some(0));
    }

    #[test]
    fn absent_devices_never_activate_a_camera() {
        // Discovery is read-only and must simply report zero devices on a
        // machine without a Desk View camera; peek/take with nothing
        // running must return None rather than crashing or blocking.
        let _ = cameras();
        assert_eq!(latest_seq(), 0);
        assert_eq!(latest_stamp(), 0.0);
        assert!(Image::peek().is_none());
        assert!(Image::take().is_none());
        assert!(error().is_none());
    }
}

/// Live page outline from the background detector: quad, steady frames, aspect.
pub fn outline()->Option<(Quad,i32,f64)>{
    let mut q=Quad::default();let mut st=0;let mut r=0.0;
    (unsafe{live_outline(q.0.as_mut_ptr().cast(),&mut st,&mut r)}==1).then_some((q,st,r))
}

/// Closest common paper size for a long/short ratio (Letter, A4, PH long).
pub fn paper_name(ratio:f64)->Option<&'static str>{
    [("Letter",1.294),("A4",1.414),("Long 8.5×13",1.529)].into_iter()
        .map(|(n,r)|(n,(ratio-r).abs()/r)).filter(|(_,e)|*e<0.06)
        .min_by(|a,b|a.1.total_cmp(&b.1)).map(|(n,_)|n)
}
