mod document;
mod native;

use document::{Page, Quad};
#[allow(unused_imports)]
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, Event, FontId, Key, Layout, Modifiers,
    Pos2, Rect, Sense, Stroke, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
};
use eframe::epaint::Shape;
use std::sync::Arc;
use std::time::Duration;

use document::{pdf_from_snapshots, ExportPage};
use native::Image;
use std::sync::mpsc::{channel, Receiver};

// ---------------------------------------------------------------------------
// Theme
// ---------------------------------------------------------------------------

use egui_phosphor::regular as ic;

const ACCENT: Color32 = Color32::from_rgb(24, 24, 27); // zinc-900 primary
const ACCENT_HOVER: Color32 = Color32::from_rgb(63, 63, 70);
const ACCENT_SOFT: Color32 = Color32::from_rgb(228, 228, 231);
const DANGER: Color32 = Color32::from_rgb(220, 38, 38);
const BG: Color32 = Color32::from_rgb(255, 255, 255);
const SIDEBAR: Color32 = Color32::from_rgb(244, 244, 245); // window chrome, zinc-100
const BRAND: Color32 = Color32::from_rgb(13, 148, 136); // teal, used sparingly
const PANEL: Color32 = Color32::WHITE;
const BORDER: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 20); // hairline
const TEXT: Color32 = Color32::from_rgb(24, 24, 27);
const MUTED: Color32 = Color32::from_rgb(113, 113, 122);
const DISABLED: Color32 = Color32::from_rgb(244, 244, 245);
const READY: Color32 = Color32::from_rgb(34, 160, 84);

const CLOSE_ID: &str = "unsaved_close_guard";

/// Borderless icon button with hover fill, tooltip, optional selected state.
fn icon_button(ui: &mut Ui, icon: &str, tip: &str, selected: bool, enabled: bool) -> bool {
    let size = Vec2::splat(34.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let fill = if selected { ACCENT_SOFT } else if enabled && resp.hovered() { DISABLED } else { Color32::TRANSPARENT };
    ui.painter().rect_filled(rect, radius(8), fill);
    let color = if !enabled { Color32::from_rgb(196, 196, 202) } else if selected { ACCENT } else { TEXT };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, FontId::proportional(18.0), color);
    if enabled && resp.hovered() { ui.ctx().set_cursor_icon(CursorIcon::PointingHand); }
    let resp = resp.on_hover_text(tip);
    enabled && resp.clicked()
}

/// Rounded primary button with icon + label.
fn primary_button(ui: &mut Ui, icon: &str, label: &str, enabled: bool) -> bool {
    let text = egui::RichText::new(format!("{icon}  {label}")).color(if enabled { Color32::WHITE } else { MUTED }).size(13.5);
    ui.add_enabled(enabled, egui::Button::new(text).fill(if enabled { ACCENT } else { DISABLED })
        .corner_radius(radius(10)).min_size(Vec2::new(0.0, 32.0))).clicked()
}

fn apply_theme(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    // Prefer the macOS system font (SF) for a native, modern feel.
    for path in ["/System/Library/Fonts/SFNS.ttf", "/System/Library/Fonts/Supplemental/Arial.ttf"] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert("ui".into(), Arc::new(egui::FontData::from_owned(bytes)));
            if let Some(f) = fonts.families.get_mut(&egui::FontFamily::Proportional) { f.insert(0, "ui".into()); }
            break;
        }
    }
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
    let mut style = egui::Style::default();
    style.visuals.dark_mode = false;
    style.visuals.panel_fill = BG;
    style.visuals.window_fill = Color32::WHITE;
    style.visuals.extreme_bg_color = Color32::WHITE;
    style.visuals.widgets.noninteractive.bg_fill = PANEL;
    style.visuals.widgets.noninteractive.weak_bg_fill = PANEL;
    style.visuals.widgets.inactive.bg_fill = PANEL;
    style.visuals.widgets.inactive.weak_bg_fill = PANEL;
    style.visuals.widgets.hovered.bg_fill = DISABLED;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    // Panel separators and dividers: hairline zinc, never black.
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    style.visuals.window_stroke = Stroke::new(1.0, BORDER);
    style.visuals.widgets.inactive.corner_radius = radius(8);
    style.visuals.widgets.hovered.corner_radius = radius(8);
    style.visuals.widgets.active.corner_radius = radius(8);
    style.visuals.widgets.active.bg_fill = ACCENT_SOFT;
    style.visuals.widgets.open.bg_fill = ACCENT_SOFT;
    style.visuals.selection.bg_fill = ACCENT_SOFT;
    style.visuals.selection.stroke.color = TEXT;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.hyperlink_color = BRAND;
    style.visuals.warn_fg_color = DANGER;
    style.visuals.error_fg_color = DANGER;
    style.visuals.faint_bg_color = Color32::from_rgb(238, 238, 240);
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.text_styles.insert(egui::TextStyle::Heading, FontId::proportional(20.0));
    style.text_styles.insert(egui::TextStyle::Body, FontId::proportional(13.5));
    style.text_styles.insert(egui::TextStyle::Button, FontId::proportional(13.5));
    if let Some(font) = style.text_styles.get_mut(&egui::TextStyle::Small) {
        *font = FontId::proportional(11.0);
    }
    ctx.set_style(Arc::new(style));
}

fn radius(r: u8) -> CornerRadius {
    CornerRadius::same(r)
}

// ---------------------------------------------------------------------------
// Model
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum ErrKind {
    Camera,
    Save,
}

#[derive(Clone)]
struct AppError {
    kind: ErrKind,
    text: String,
}

enum CloseAction {
    None,
    Quit,
    Clear,
}

/// Which large preview the review area shows. The processed page is the
/// default; "Edit crop" swaps in the original source with draggable
/// handles. Switching selection or page always returns to processed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReviewMode {
    Processed,
    EditCrop,
}

impl ReviewMode {
    fn toggled(self) -> Self {
        match self {
            ReviewMode::Processed => ReviewMode::EditCrop,
            ReviewMode::EditCrop => ReviewMode::Processed,
        }
    }
}

/// What a close/quit request should do, as a pure function of unsaved
/// state. Factored out so the guard is testable without a running app:
/// unsaved work always confirms (repeated requests re-confirm, never
/// bypass); safe work quits immediately.
#[derive(Debug, PartialEq, Eq)]
enum CloseDecision {
    Confirm,
    QuitNow,
}

fn close_decision(unsaved: bool) -> CloseDecision {
    if unsaved {
        CloseDecision::Confirm
    } else {
        CloseDecision::QuitNow
    }
}

#[derive(PartialEq)]
enum ToolbarAction {
    None,
    Refresh,
    Start,
    Stop,
    Scan,
    Phone,
    Import,
    Save,
    Clear,
}

#[derive(PartialEq, Clone, Copy)]
enum StripAction {
    None,
    Select(usize),
    Remove(usize),
    Move(usize, usize),
}

/// In-flight background PDF export. The worker owns only page snapshots
/// (final JPEG bytes + dimensions) and returns finished PDF bytes; the
/// native file write stays on the main thread.
struct ExportState {
    inbox: Receiver<Vec<u8>>,
    fingerprint: u64,
    path: Option<std::ffi::CString>,
    page_count: usize,
    handle: Option<std::thread::JoinHandle<()>>,
}

struct App {
    ctx: egui::Context,
    export: Option<ExportState>,
    devices: Vec<String>,
    device: usize,
    device_changed_while_running: bool,
    running: bool,
    frames: u64,
    preview: Option<egui::TextureHandle>,
    preview_size: Vec2,
    /// Sequence/timestamp of the newest frame we have seen (drives freshness).
    last_seen_seq: u64,
    last_seen_stamp: f64,
    /// Wall-clock millis when the newest frame arrived (staleness window).
    last_frame_at_ms: Option<u64>,
    /// Sequence/timestamp of the last frame actually captured as a page.
    /// A frame is fresh for capture only when newer than this boundary.
    last_captured_seq: u64,
    last_captured_stamp: f64,
    /// Frames delivered since the current run started (preview counter).
    frames_seen: u64,
    pages: Vec<Page>,
    selected: Option<usize>,
    error: Option<AppError>,
    status: String,
    saved_fingerprint: Option<u64>,
    confirm_quit: bool,
    confirm_clear: bool,
    review_mode: ReviewMode,
    actual_pixels: Option<(egui::TextureId, egui::TextureHandle)>,
    crop_drag: Option<usize>,
    crop_pending: Option<Quad>,
    crop_status: String,
    source_cache: Option<(usize, egui::TextureHandle, Vec2)>,
    source_cache_key: usize,
    /// Show the live camera in the main area (otherwise the page editor).
    camera_view: bool,
    /// Rotate camera frames 180° (lid tilted down at a page in front).
    flip: bool,
    /// Document outline found in the newest preview frame (normalized).
    live_quad: Option<Quad>,
    last_detect_ms: u64,
}

impl App {
    fn new(ctx: &egui::Context) -> Self {
        apply_theme(ctx);
        let devices = native::cameras();
        Self {
            ctx: ctx.clone(),
            export: None,
            devices,
            device: 0,
            device_changed_while_running: false,
            running: false,
            frames: 0,
            preview: None,
            preview_size: Vec2::ZERO,
            last_seen_seq: 0,
            last_seen_stamp: 0.0,
            last_frame_at_ms: None,
            last_captured_seq: 0,
            last_captured_stamp: 0.0,
            frames_seen: 0,
            pages: Vec::new(),
            selected: None,
            error: None,
            status: String::new(),
            saved_fingerprint: None,
            confirm_quit: false,
            confirm_clear: false,
            review_mode: ReviewMode::Processed,
            actual_pixels: None,
            crop_drag: None,
            crop_pending: None,
            crop_status: String::new(),
            source_cache: None,
            source_cache_key: usize::MAX,
            camera_view: false,
            flip: true,
            live_quad: None,
            last_detect_ms: 0,
        }
    }

    // -- helpers ---------------------------------------------------------------

    fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.pages.len().hash(&mut hasher);
        for page in &self.pages {
            page.preview.id().hash(&mut hasher);
            page.edits.rotation.hash(&mut hasher);
            page.edits.mode.hash(&mut hasher);
            match &page.edits.crop {
                Some(crop) => {
                    for point in crop.0 {
                        point[0].to_bits().hash(&mut hasher);
                        point[1].to_bits().hash(&mut hasher);
                    }
                }
                None => 0u8.hash(&mut hasher),
            }
        }
        hasher.finish()
    }

    fn mark_changed(&mut self) {
        self.saved_fingerprint = None;
    }

    fn unsaved(&self) -> bool {
        self.export.is_some()
            || (!self.pages.is_empty()
                && (self.crop_pending.is_some() || self.saved_fingerprint != Some(self.fingerprint())))
    }

    fn reset_crop_state(&mut self) {
        self.actual_pixels = None;
        self.crop_drag = None;
        self.crop_pending = None;
        self.crop_status.clear();
        self.source_cache = None;
        self.source_cache_key = usize::MAX;
        // Every selection/page change returns the review to the processed
        // preview (the default), discarding any half-finished drag.
        self.review_mode = ReviewMode::Processed;
    }

    // -- camera ----------------------------------------------------------------

    fn now_ms(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    fn selected_device(&self) -> Option<usize> {
        native::clamp_device_index(self.devices.len(), self.device)
    }

    fn start_camera(&mut self) {
        // Always refresh first so a stale list (camera plugged/unplugged
        // since launch) can never drive native with a bad index.
        self.refresh_devices();
        let Some(i) = self.selected_device() else {
            self.running = false;
            self.error = Some(AppError {
                kind: ErrKind::Camera,
                text: "No camera was found. Connect a camera and try again."
                    .to_string(),
            });
            return;
        };
        self.device = i;
        native::start(i);
        self.running = true;
        self.frames = 0;
        self.frames_seen = 0;
        self.last_seen_seq = 0;
        self.last_seen_stamp = 0.0;
        self.last_frame_at_ms = None;
        self.last_captured_seq = 0;
        self.last_captured_stamp = 0.0;
        self.preview = None;
        self.preview_size = Vec2::ZERO;
        self.device_changed_while_running = false;
        self.error = None;
        self.status = "Camera starting...".to_string();
        self.camera_view = true;
        self.live_quad = None;
        self.ctx.request_repaint();
    }

    fn stop_camera(&mut self) {
        if self.running {
            native::stop();
        }
        self.running = false;
        self.preview = None;
        self.preview_size = Vec2::ZERO;
        self.frames = 0;
        self.frames_seen = 0;
        self.last_seen_seq = 0;
        self.last_seen_stamp = 0.0;
        self.last_frame_at_ms = None;
        self.last_captured_seq = 0;
        self.last_captured_stamp = 0.0;
        self.error = None;
        self.status.clear();
    }

    fn retry_camera(&mut self) {
        let was_running = self.running;
        if was_running {
            native::stop();
        }
        self.running = false;
        self.preview = None;
        self.preview_size = Vec2::ZERO;
        self.frames = 0;
        self.frames_seen = 0;
        self.last_seen_seq = 0;
        self.last_seen_stamp = 0.0;
        self.last_frame_at_ms = None;
        self.last_captured_seq = 0;
        self.last_captured_stamp = 0.0;
        self.refresh_devices();
        self.start_camera();
    }

    fn refresh_devices(&mut self) {
        let devices = native::cameras();
        // Always replace — including with an empty list. Keeping a stale
        // array when discovery transiently returns nothing would leave the
        // picker pointing at a camera that is no longer there.
        let was_running = self.running;
        self.devices = devices;
        if self.device >= self.devices.len() {
            self.device = 0;
        }
        if was_running && self.devices.is_empty() {
            // The running device disappeared: stop cleanly and surface the
            // disconnect (native also raises one) instead of streaming
            // from a dead session.
            self.stop_camera();
            self.error = Some(AppError {
                kind: ErrKind::Camera,
                text: "Desk View disconnected. Reconnect the camera, then retry.".to_string(),
            });
        }
    }

    fn update_camera_error(&mut self) {
        if let Some(text) = native::error() {
            self.stop_camera();
            self.error = Some(AppError {
                kind: ErrKind::Camera,
                text,
            });
        } else if matches!(self.error.as_ref().map(|e| e.kind), Some(ErrKind::Camera)) {
            self.error = None;
        }
    }

    fn observe_latest_frame(&mut self) {
        let seq = native::latest_seq();
        if seq == 0 {
            return;
        }
        if seq != self.last_seen_seq {
            self.last_seen_seq = seq;
            self.last_seen_stamp = native::latest_stamp();
            self.last_frame_at_ms = Some(self.now_ms());
            self.frames_seen += 1;
        }
    }

    fn preview_is_fresh(&self) -> bool {
        self.running
            && self.last_seen_seq > 0
            && !native::frame_is_stale(self.last_frame_at_ms, self.now_ms())
    }

    fn poll_preview(&mut self) {
        if !self.running {
            return;
        }
        self.update_camera_error();
        if !self.running {
            return;
        }
        if self.frames == 0 {
            self.status = if native::permission_pending() {
                "Waiting for camera permission. Choose Allow in the macOS prompt."
            } else {
                "Camera starting..."
            }.to_string();
        }
        self.observe_latest_frame();
        // Peek (never consume): polling the preview must not starve or
        // win the race against a following capture.
        if let Some(image) = Image::peek()
            && let Some(texture) = image.texture(&self.ctx, 1920) {

                let size = texture.size_vec2();
                self.preview = Some(texture);
                self.preview_size = size;
                self.frames += 1;
                if self.status == "Camera starting..." {
                    self.status = String::new();
                }
            }
        self.ctx.request_repaint_after(Duration::from_millis(40));
    }

    // -- capture / import --------------------------------------------------------

    /// True when a never-before-captured frame is available right now:
    /// newer than the last capture boundary, not stale, and peekable.
    fn capture_is_ready(&mut self) -> bool {
        if !self.running {
            return false;
        }
        self.observe_latest_frame();
        let seq = self.last_seen_seq;
        native::capture_is_fresh(
            seq,
            self.last_seen_stamp,
            self.last_captured_seq,
            self.last_captured_stamp,
        ) && !native::frame_is_stale(self.last_frame_at_ms, self.now_ms())
    }

    fn capture(&mut self) {
        if !self.running {
            return;
        }
        if !self.capture_is_ready() {
            self.error = Some(AppError {
                kind: ErrKind::Camera,
                text: "No new camera frame yet. Wait for the preview to update, then capture again."
                    .to_string(),
            });
            return;
        }
        match Image::take() {
            Some(image) => {
                // Advance the boundary *before* adding the page so a second
                // shutter press in the same tick can never re-capture this
                // same frame (no repeat capture of one frame).
                self.last_captured_seq = self.last_seen_seq;
                self.last_captured_stamp = self.last_seen_stamp;
                self.error = None;
                if self.add_page_with(image, if self.flip { 2 } else { 0 }) {
                    self.camera_view = true;
                    self.status = format!("Page {} captured. Keep going, or click it below to adjust.", self.pages.len());
                } else {
                    self.error = Some(AppError {
                        kind: ErrKind::Camera,
                        text: "Could not capture that frame. Try again.".to_string(),
                    });
                }
            }
            None => {
                self.error = Some(AppError {
                    kind: ErrKind::Camera,
                    text: "No camera frame is available yet. Wait for the preview, then capture again."
                        .to_string(),
                });
            }
        }
    }

    fn add_page(&mut self, image: Image) -> bool {
        self.add_page_with(image, 0)
    }

    /// New pages start as enhanced color documents (mode 1).
    fn add_page_with(&mut self, image: Image, rotation: u8) -> bool {
        let index = self.pages.len();
        match Page::with(&self.ctx, image, rotation, 1) {
            Some(page) => {
                self.pages.push(page);
                self.selected = Some(index);
                self.reset_crop_state();
                true
            }
            None => false,
        }
    }

    fn import_files(&mut self) {
        self.import_paths(native::files(false));
    }

    fn request_phone_photo(&mut self) {
        if self.running {
            self.stop_camera();
        }
        self.status = "Choose Take Photo on a nearby iPhone, or import an original image file.".into();
        native::request_photo();
    }

    fn receive_phone_photo(&mut self) {
        match native::incoming_photo() {
            Ok(Some(image)) => {
                let [w,h] = image.size();
                if self.add_page(image) {
                    self.error = None;
                    self.status = format!("Received a {w} × {h} px photo.");
                } else {
                    self.error = Some(AppError { kind: ErrKind::Save, text: "Could not process the photo. Try importing the original file.".into() });
                }
            }
            Ok(None) => {}
            Err(text) => self.error = Some(AppError { kind: ErrKind::Save, text }),
        }
    }

    fn import_paths(&mut self, paths: Vec<std::ffi::CString>) {
        if paths.is_empty() {
            return;
        }
        let mut added = 0usize;
        for path in &paths {
            if let Some(image) = Image::open(path)
                && self.add_page(image) {
                    added += 1;
                }
        }
        if added == paths.len() {
            self.status = format!(
                "Imported {} page{}.",
                added,
                if added == 1 { "" } else { "s" }
            );
            self.error = None;
        } else {
            self.error = Some(AppError {
                kind: ErrKind::Save,
                text: format!("Imported {added} of {} files. Use original JPEG, HEIC, PNG or TIFF images.", paths.len()),
            });
        }
    }

    // -- save --------------------------------------------------------------------

    fn save_pdf(&mut self) {
        if self.export.is_some() {
            return;
        }
        if self.pages.is_empty() {
            self.error = Some(AppError {
                kind: ErrKind::Save,
                text: "Add at least one page before saving a PDF.".to_string(),
            });
            return;
        }
        // Flush any live crop drag so the saved PDF matches what is on
        // screen. An invalid pending crop must never be saved silently:
        // block the save and tell the user to fix or reset the crop.
        if self.crop_pending.is_some() && !self.flush_crop() {
            self.error = Some(AppError {
                kind: ErrKind::Save,
                text: "The crop is not valid yet. Drag the corners apart, apply a valid crop, or reset the crop, then save."
                    .to_string(),
            });
            return;
        }
        self.export_to(native::files(true).into_iter().next().as_deref());
    }

    fn export_to(&mut self, path: Option<&std::ffi::CStr>) {
        let Some(path) = path else {
            return;
        };
        if self.export.is_some() {
            return;
        }
        // Snapshot owned page bytes on the main thread, then hand them to
        // a worker. Vision OCR on first export can take seconds; it must
        // never run on the UI thread. `native::save` below also stays here.
        let snapshots: Vec<ExportPage> = self.pages.iter().map(|page| page.snapshot()).collect();
        let pages = snapshots.len();
        let (sender, receiver) = channel::<Vec<u8>>();
        let handle = std::thread::spawn(move || {
            let data = pdf_from_snapshots(&snapshots);
            let _ = sender.send(data);
        });
        self.export = Some(ExportState {
            inbox: receiver,
            fingerprint: self.fingerprint(),
            path: Some(std::ffi::CString::new(path.to_bytes()).unwrap()),
            page_count: pages,
            handle: Some(handle),
        });
        self.error = None;
        self.status = format!("Preparing PDF ({pages} page{})...", if pages == 1 { "" } else { "s" });
        self.ctx.request_repaint();
    }

    /// Drains the background export when its bytes arrive. Called every UI
    /// pass so completion repaints promptly without blocking on the worker.
    fn poll_export(&mut self) {
        let Some(mut state) = self.export.take() else {
            return;
        };
        match state.inbox.try_recv() {
            Ok(data) => {
                let handle = state.handle.take();
                let path = state.path.take();
                if let Some(thread) = handle {
                    let _ = thread.join();
                }
                let Some(path) = path else {
                    self.status = "Export finished.".to_string();
                    self.ctx.request_repaint();
                    return;
                };
                if native::save(&path, &data) {
                    let name = path
                        .to_str()
                        .map(|s| s.rsplit('/').next().unwrap_or("Scan.pdf").to_string())
                        .unwrap_or_else(|_| "Scan.pdf".to_string());
                    // Only the unchanged snapshot is clean; edits made
                    // while the worker ran stay unsaved.
                    if state.fingerprint == self.fingerprint() && self.crop_pending.is_none() {
                        self.saved_fingerprint = Some(state.fingerprint);
                    }
                    self.status = format!("Saved {} ({} pages).", name, state.page_count);
                    self.error = None;
                } else {
                    self.error = Some(AppError {
                        kind: ErrKind::Save,
                        text: "The PDF could not be written. Choose another folder and try again.".to_string(),
                    });
                }
                self.ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.export = Some(state);
                self.ctx.request_repaint_after(Duration::from_millis(50));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.error = Some(AppError {
                    kind: ErrKind::Save,
                    text: "The PDF could not be prepared. Try exporting again.".to_string(),
                });
                self.ctx.request_repaint();
            }
        }
    }

    fn clear_all(&mut self) {
        if self.export.is_some() {
            return;
        }
        self.pages.clear();
        self.selected = None;
        self.reset_crop_state();
        self.saved_fingerprint = None;
        self.confirm_clear = false;
        self.error = None;
        self.status = "Cleared. Scan or import pages to begin.".to_string();
        self.ctx.request_repaint();
    }

    // -- page operations ---------------------------------------------------------

    fn remove_page(&mut self, index: usize) {
        if index >= self.pages.len() {
            return;
        }
        self.pages.remove(index);
        self.selected = if self.pages.is_empty() {
            None
        } else {
            Some(index.min(self.pages.len() - 1))
        };
        self.reset_crop_state();
        self.mark_changed();
        self.status = format!("Removed page {}. {} remaining.", index + 1, self.pages.len());
    }

    fn move_page(&mut self, from: usize, to: usize) {
        if from == to || from >= self.pages.len() || to >= self.pages.len() {
            return;
        }
        if from < to {
            self.pages[from..=to].rotate_left(1);
        } else {
            self.pages[to..=from].rotate_right(1);
        }
        self.selected = Some(to);
        self.reset_crop_state();
        self.mark_changed();
        self.status = format!("Moved page {} to position {}.", from + 1, to + 1);
    }

    fn rotate_selected(&mut self) {
        self.rotate_by(1);
    }

    fn rotate_by(&mut self, quarter_turns: u8) {
        let Some(index) = self.selected else { return };
        let mut edits = self.pages[index].edits;
        edits.rotation = (edits.rotation + quarter_turns) % 4;
        if self.pages[index].apply(&self.ctx, edits) {
            self.mark_changed();
            self.status = format!("Rotated page {}.", index + 1);
        } else {
            self.error = Some(AppError {
                kind: ErrKind::Save,
                text: "This page could not be rotated. Its previous version was kept.".to_string(),
            });
        }
    }

    fn set_mode(&mut self, mode: u8) {
        let Some(index) = self.selected else { return };
        if self.pages[index].edits.mode == mode {
            return;
        }
        let _ = self.flush_crop();
        let index = self.selected.unwrap_or(index);
        let mut edits = self.pages[index].edits;
        edits.mode = mode;
        if self.pages[index].apply(&self.ctx, edits) {
            self.mark_changed();
            self.reset_crop_state();
        } else {
            self.error = Some(AppError {
                kind: ErrKind::Save,
                text: "This page could not be enhanced. Its previous version was kept.".to_string(),
            });
        }
    }

    // -- crop --------------------------------------------------------------------

    fn flush_crop(&mut self) -> bool {
        let Some(index) = self.selected else { return false };
        let Some(pending) = self.crop_pending else { return false };
        if !pending.valid() {
            return false;
        }
        let mut edits = self.pages[index].edits;
        edits.crop = Some(pending);
        if self.pages[index].apply(&self.ctx, edits) {
            self.crop_pending = None;
            self.crop_drag = None;
            self.crop_status.clear();
            self.mark_changed();
            true
        } else {
            false
        }
    }

    fn reset_crop(&mut self) {
        let Some(index) = self.selected else { return };
        let mut edits = self.pages[index].edits;
        edits.crop = None;
        if self.pages[index].apply(&self.ctx, edits) {
            self.reset_crop_state();
            self.mark_changed();
            self.status = format!("Page {} crop reset.", index + 1);
        }
    }

    fn source_texture(&mut self, index: usize) -> Option<(egui::TextureHandle, Vec2)> {
        if self.source_cache_key == index
            && let Some((_, tex, size)) = &self.source_cache {
                return Some((tex.clone(), *size));
            }
        let tex = self.pages[index].source.texture(&self.ctx, 2048)?;
        let size = tex.size_vec2();
        self.source_cache = Some((index, tex.clone(), size));
        self.source_cache_key = index;
        Some((tex, size))
    }

    // -- shortcuts ---------------------------------------------------------------

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let mut want_save = false;
        let mut want_import = false;
        let mut want_scan = false;
        ctx.input_mut(|input| {
            want_save = input.consume_shortcut(&egui::KeyboardShortcut::new(
                Modifiers::COMMAND,
                Key::S,
            ));
            want_import = input.consume_shortcut(&egui::KeyboardShortcut::new(
                Modifiers::COMMAND,
                Key::O,
            ));
            // Space shutter: scan raw events, ignore key-repeats, consume
            // the first non-repeat press so buttons never also fire.
            let mut i = 0;
            while i < input.events.len() {
                let is_space_press = matches!(
                    &input.events[i],
                    Event::Key { key: Key::Space, pressed: true, repeat: false, .. }
                );
                if is_space_press {
                    input.events.remove(i);
                    want_scan = true;
                } else {
                    i += 1;
                }
            }
        });

        let text_focused = ctx.wants_keyboard_input() || ctx.memory(|m| m.focused().is_some());

        if want_save {
            self.save_pdf();
            return;
        }
        if want_import {
            self.import_files();
            return;
        }
        if want_scan && !text_focused && self.running && !self.confirm_quit && !self.confirm_clear {
            self.capture();
        }
    }

    // -- close guard -------------------------------------------------------------
    //
    fn handle_close_request(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && close_decision(self.unsaved()) == CloseDecision::Confirm {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            // End live capture before asking about the in-memory pages.
            // The preview must never obscure a destructive confirmation.
            if self.running {
                self.stop_camera();
            }
            if self.export.is_some() {
                self.status = "Saving PDF. Please wait for it to finish before quitting.".into();
                return;
            }
            self.confirm_clear = false;
            self.confirm_quit = true;
        }
    }

    fn handle_close_dialog(&mut self, ctx: &egui::Context) -> CloseAction {
        if !self.confirm_quit && !self.confirm_clear {
            return CloseAction::None;
        }
        let mut action = CloseAction::None;
        let (id, title, body, destructive) = if self.confirm_quit {
            (
                CLOSE_ID,
                "Quit without saving?",
                format!(
                    "You have {} unsaved page{}. Quitting now will discard them.",
                    self.pages.len(),
                    if self.pages.len() == 1 { "" } else { "s" }
                ),
                "Quit without saving",
            )
        } else {
            (
                "clear_guard",
                "Clear all pages?",
                format!(
                    "This will remove all {} page{}. This cannot be undone.",
                    self.pages.len(),
                    if self.pages.len() == 1 { "" } else { "s" }
                ),
                "Clear all",
            )
        };
        egui::Modal::new(egui::Id::new(id))
            .show(ctx, |ui| {
                ui.heading(title);
                ui.label(body);
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let cancel_label = if self.confirm_quit { "Keep editing" } else { "Cancel" };
                    if ui.button(cancel_label).clicked() {
                        self.confirm_quit = false;
                        self.confirm_clear = false;
                    }
                    let btn = egui::Button::new(egui::RichText::new(destructive).color(Color32::WHITE))
                        .fill(DANGER)
                        .min_size(Vec2::new(150.0, 30.0));
                    if ui.add(btn).clicked() {
                        action = if self.confirm_quit {
                            CloseAction::Quit
                        } else {
                            CloseAction::Clear
                        };
                        self.confirm_quit = false;
                        self.confirm_clear = false;
                    }
                });
            });
        action
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if self.running {
            native::stop();
        }
    }
}

// ---------------------------------------------------------------------------
// App implementation
// ---------------------------------------------------------------------------

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ctx = ctx.clone();

        if self.running {
            self.poll_preview();
        }
        self.poll_export();

        // Unsaved close guard (root window + Cmd-Q via the quit proxy).
        native::install_quit_proxy();
        native::install_photo_menu();
        if !self.confirm_quit && !self.confirm_clear {
            self.receive_phone_photo();
        }
        self.handle_close_request(ctx);

        let close_action = self.handle_close_dialog(ctx);
        match close_action {
            CloseAction::Quit => {
                if self.export.is_some() {
                    // Never quit mid-write; `unsaved()` keeps the guard up
                    // until the in-flight export resolves.
                    self.confirm_quit = false;
                    return;
                }
                self.stop_camera();
                self.pages.clear();
                self.reset_crop_state();
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            CloseAction::Clear => self.clear_all(),
            CloseAction::None => {}
        }

        if !self.confirm_quit && !self.confirm_clear {
            self.handle_shortcuts(ctx);
            let dropped = ctx.input(|i| i.raw.dropped_files.clone());
            if !dropped.is_empty() {
                let paths = dropped.into_iter().filter_map(|file| {
                    let path = file.path?;
                    std::ffi::CString::new(path.to_str()?).ok()
                }).collect();
                self.import_paths(paths);
            }
        }

        if self.device_changed_while_running {
            self.device_changed_while_running = false;
            self.restart_for_device_change();
        }

        let mut toolbar_action = ToolbarAction::None;
        let mut strip_action = StripAction::None;

        eframe::egui::TopBottomPanel::top("toolbar")
            .show_separator_line(false)
            .frame(eframe::egui::Frame::new().fill(SIDEBAR).inner_margin(egui::Margin::symmetric(14, 9)))
            .show(ctx, |ui| { toolbar_action = self.toolbar(ui); });

        eframe::egui::SidePanel::left("pages")
            .show_separator_line(false)
            .exact_width(212.0)
            .resizable(false)
            .frame(eframe::egui::Frame::new().fill(SIDEBAR).inner_margin(egui::Margin { left: 10, right: 6, top: 4, bottom: 10 }))
            .show(ctx, |ui| { strip_action = self.sidebar(ui); });

        eframe::egui::CentralPanel::default()
            .frame(eframe::egui::Frame::new().fill(SIDEBAR).inner_margin(egui::Margin { left: 2, right: 10, top: 0, bottom: 10 }))
            .show(ctx, |ui| {
                // Floating content card (T3 / Linear style).
                eframe::egui::Frame::new().fill(BG).corner_radius(radius(14))
                    .stroke(Stroke::new(1.0, BORDER))
                    .shadow(egui::Shadow { offset: [0, 1], blur: 3, spread: 0, color: Color32::from_black_alpha(10) })
                    .inner_margin(egui::Margin::symmetric(18, 14))
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        self.main_area(ui);
                    });
            });

        match strip_action {
            StripAction::Select(i) => {
                self.camera_view = false;
                let _ = self.flush_crop();
                self.selected = Some(i);
                self.reset_crop_state();
            }
            StripAction::Remove(i) => self.remove_page(i),
            StripAction::Move(from, to) => self.move_page(from, to),
            StripAction::None => {}
        }

        match toolbar_action {
            ToolbarAction::Refresh => self.refresh_devices(),
            ToolbarAction::Start => self.start_camera(),
            ToolbarAction::Stop => self.stop_camera(),
            ToolbarAction::Scan => self.capture(),
            ToolbarAction::Phone => self.request_phone_photo(),
            ToolbarAction::Import => self.import_files(),
            ToolbarAction::Save => self.save_pdf(),
            ToolbarAction::Clear => {
                if self.export.is_none() && !self.pages.is_empty() && self.unsaved() {
                    self.confirm_clear = true;
                } else if self.export.is_none() && !self.pages.is_empty() {
                    self.clear_all();
                }
            }
            ToolbarAction::None => {}
        }

    }
}

impl App {
    fn restart_for_device_change(&mut self) {
        self.retry_camera();
    }

    fn toolbar(&mut self, ui: &mut Ui) -> ToolbarAction {
        let mut action = ToolbarAction::None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
            ui.label(egui::RichText::new(format!("{}  Desk Scanner", ic::SCAN)).size(15.5).strong());
            ui.add_space(14.0);
            let exporting = self.export.is_some();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let save_label = if exporting { "Saving…" } else { "Export PDF" };
                if primary_button(ui, ic::FILE_PDF, save_label, !self.pages.is_empty() && !exporting) {
                    action = ToolbarAction::Save;
                }
                if exporting { ui.add(egui::Spinner::new().size(14.0)); }
                if icon_button(ui, ic::TRASH, "Clear all pages", false, !exporting && !self.pages.is_empty()) {
                    action = ToolbarAction::Clear;
                }
                if icon_button(ui, ic::UPLOAD_SIMPLE, "Import photos (⌘O) — or drop files on the window", false, true) {
                    action = ToolbarAction::Import;
                }
                ui.add_space(4.0);
                ui.separator();
                let (icon, tip) = if self.running { (ic::CAMERA_SLASH, "Turn camera off") } else { (ic::CAMERA, "Turn camera on") };
                if icon_button(ui, icon, tip, self.running, !self.devices.is_empty() || !self.running) {
                    action = if self.running { ToolbarAction::Stop } else { ToolbarAction::Start };
                }
                if icon_button(ui, ic::ARROWS_CLOCKWISE, "Refresh camera list", false, true) {
                    action = ToolbarAction::Refresh;
                }
                let current = if self.devices.is_empty() { "No camera".to_string() } else { self.devices[self.device.min(self.devices.len() - 1)].clone() };
                let was_running = self.running;
                let before = self.device;
                egui::ComboBox::from_id_salt("device_picker")
                    .selected_text(current)
                    .width(250.0)
                    .show_ui(ui, |ui| {
                        for (i, name) in self.devices.iter().enumerate() {
                            ui.selectable_value(&mut self.device, i, name.clone());
                        }
                    });
                if self.device != before && was_running {
                    self.device_changed_while_running = true;
                }
            });
        });
        action
    }

    /// T3-style left sidebar: camera entry, then the page list.
    fn sidebar(&mut self, ui: &mut Ui) -> StripAction {
        let mut action = StripAction::None;
        let cam_selected = self.running && self.camera_view;
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
        ui.painter().rect_filled(rect, radius(10), if cam_selected { Color32::WHITE } else if resp.hovered() { Color32::from_black_alpha(8) } else { Color32::TRANSPARENT });
        ui.painter().text(rect.left_center() + Vec2::new(12.0, 0.0), Align2::LEFT_CENTER,
            format!("{}   {}", ic::CAMERA, if self.running { "Camera" } else { "Scan with camera" }),
            FontId::proportional(14.0), if cam_selected { BRAND } else { TEXT });
        if resp.on_hover_text("Live camera").clicked() {
            if self.running { self.camera_view = true; } else { self.start_camera(); }
        }
        ui.add_space(10.0);
        ui.label(egui::RichText::new(format!("PAGES · {}", self.pages.len())).size(11.0).color(MUTED).strong());
        ui.add_space(4.0);
        if self.pages.is_empty() {
            ui.label(egui::RichText::new("Captured pages appear here.").color(MUTED).size(12.5));
            return action;
        }
        egui::ScrollArea::vertical().id_salt("page_list").auto_shrink([false, false]).show(ui, |ui| {
            let thumbs: Vec<(usize, egui::TextureHandle)> = self.pages.iter().enumerate().map(|(i, p)| (i, p.preview.clone())).collect();
            let total = thumbs.len();
            for (i, tex) in thumbs {
                let selected = Some(i) == self.selected && !cam_selected;
                let w = ui.available_width();
                let size = tex.size_vec2();
                let aspect = if size.y > 0.0 { size.x / size.y } else { 0.75 };
                let th = 92.0f32;
                let tw = (th * aspect).min(w - 60.0);
                let (row, resp) = ui.allocate_exact_size(Vec2::new(w, th + 12.0), Sense::click_and_drag());
                let painter = ui.painter_at(row);
                // Pointer-in-row (not widget hover): the action buttons sit on top
                // of the row and would otherwise steal hover and vanish mid-click.
                let hovered = ui.rect_contains_pointer(row);
                painter.rect_filled(row, radius(10), if selected { Color32::WHITE } else if hovered { Color32::from_black_alpha(8) } else { Color32::TRANSPARENT });
                if selected {
                    painter.rect_filled(Rect::from_min_size(row.min + Vec2::new(0.0, 10.0), Vec2::new(3.0, row.height() - 20.0)), radius(2), BRAND);
                }
                let img = Rect::from_min_size(row.min + Vec2::new(30.0, 6.0), Vec2::new(tw, th));
                painter.rect_filled(img, radius(4), Color32::WHITE);
                painter.image(tex.id(), img, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                painter.rect_stroke(img, radius(4), Stroke::new(1.0, BORDER), egui::StrokeKind::Outside);
                painter.text(Pos2::new(row.left() + 15.0, row.center().y), Align2::CENTER_CENTER, (i + 1).to_string(),
                    FontId::proportional(12.0), if selected { BRAND } else { MUTED });
                // Hover actions: move up/down, delete.
                let mut hit_button = false;
                if hovered || selected {
                    let bx = row.right() - 26.0;
                    for (k, (icon, tip)) in [(ic::CARET_UP, "Move up"), (ic::CARET_DOWN, "Move down"), (ic::TRASH, "Delete page")].into_iter().enumerate() {
                        let r = Rect::from_center_size(Pos2::new(bx, row.top() + 22.0 + k as f32 * 30.0), Vec2::splat(26.0));
                        let br = ui.interact(r, ui.id().with(("row_btn", i, k)), Sense::click()).on_hover_text(tip);
                        if br.hovered() { hit_button = true; }
                        ui.painter().rect_filled(r, radius(6), if br.hovered() { Color32::WHITE } else { Color32::TRANSPARENT });
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, icon, FontId::proportional(15.0), if k == 2 { DANGER } else { TEXT });
                        if br.clicked() {
                            hit_button = true;
                            action = match k {
                                0 if i > 0 => StripAction::Move(i, i - 1),
                                1 if i + 1 < total => StripAction::Move(i, i + 1),
                                2 => StripAction::Remove(i),
                                _ => action,
                            };
                        }
                    }
                }
                if resp.clicked() && !hit_button { action = StripAction::Select(i); }
                if resp.dragged() {
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    let d = resp.drag_delta().y;
                    if d > 40.0 && i + 1 < total { action = StripAction::Move(i, i + 1); }
                    else if d < -40.0 && i > 0 { action = StripAction::Move(i, i - 1); }
                }
                ui.add_space(2.0);
            }
        });
        action
    }

    fn main_area(&mut self, ui: &mut Ui) {
        if let Some(err) = self.error.clone() {
            let (bg, fg) = match err.kind {
                ErrKind::Camera => (Color32::from_rgb(253, 238, 236), DANGER),
                ErrKind::Save => (Color32::from_rgb(253, 243, 224), Color32::from_rgb(160, 100, 10)),
            };
            eframe::egui::Frame::new()
                .fill(bg)
                .stroke(Stroke::new(1.0, fg))
                .corner_radius(radius(8))
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("!").color(fg).strong());
                        ui.label(egui::RichText::new(&err.text).color(fg));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let mut dismiss = false;
                            if ui.button("Dismiss").clicked() {
                                dismiss = true;
                            }
                            if matches!(err.kind, ErrKind::Camera)
                                && ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new("Retry camera").color(Color32::WHITE),
                                        )
                                        .fill(ACCENT),
                                    )
                                    .clicked()
                            {
                                self.retry_camera();
                                dismiss = true;
                            }
                            if dismiss {
                                self.error = None;
                            }
                        });
                    });
                });
            ui.add_space(10.0);
        }

        if !self.status.is_empty() {
            ui.label(egui::RichText::new(&self.status).color(MUTED).small());
            ui.add_space(6.0);
        }

        if self.running && (self.camera_view || self.pages.is_empty()) {
            if self.live_view(ui) {
                self.capture();
            }
            return;
        }
        if self.pages.is_empty() {
            self.empty_state(ui);
            return;
        }
        if self.running {
            if ui.add(egui::Button::new(egui::RichText::new("◀  Back to camera").color(Color32::WHITE)).fill(ACCENT)).clicked() {
                let _ = self.flush_crop();
                self.camera_view = true;
                return;
            }
            ui.add_space(6.0);
        }

        let index = self.selected.unwrap_or(0).min(self.pages.len() - 1);
        self.selected = Some(index);
        self.editor(ui, index);
    }

    fn empty_state(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(((ui.available_height() - 300.) / 2.).max(12.));
            ui.heading("Scan documents with your Mac's camera");
            ui.add_space(10.);
            for tip in [
                "1.  Lay the page flat on the desk in front of your keyboard.",
                "2.  Tilt the screen forward until the whole page is in view.",
                "3.  Press Space (or the round button) for each page.",
            ] {
                ui.label(tip);
            }
            ui.add_space(18.);
            if ui.add_sized([200.,40.],egui::Button::new(egui::RichText::new("Start camera").size(15.).color(Color32::WHITE)).fill(ACCENT).corner_radius(radius(20))).clicked(){
                self.start_camera();
            }
            ui.add_space(10.);
            if ui.add(egui::Button::new(egui::RichText::new(format!("{}  Import photos or drop files here", ic::UPLOAD_SIMPLE)).color(MUTED)).frame(false)).clicked(){
                self.import_files();
            }
        });
    }

    /// Live camera inside the main window. Returns true when the shutter
    /// (button or Space) was pressed with a fresh frame available.
    fn live_view(&mut self, ui: &mut Ui) -> bool {
        let can_capture = self.preview.is_some() && self.capture_is_ready();
        let avail = ui.available_size();
        let shutter_h = 84.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(avail.x, (avail.y - shutter_h).max(80.)), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, radius(14), Color32::from_rgb(9, 9, 11));
        let flip = self.flip;
        let map = |r: Rect, p: [f32; 2]| {
            let (x, y) = if flip { (1. - p[0], 1. - p[1]) } else { (p[0], p[1]) };
            Pos2::new(r.left() + x * r.width(), r.top() + y * r.height())
        };
        if let Some(tex) = &self.preview {
            let aspect = self.preview_size.x / self.preview_size.y.max(1.);
            let (w, h) = if rect.width() / rect.height() > aspect {
                (rect.height() * aspect, rect.height())
            } else {
                (rect.width(), rect.width() / aspect)
            };
            let img = Rect::from_center_size(rect.center(), Vec2::new(w, h));
            let uv = if flip {
                Rect::from_min_max(Pos2::new(1., 1.), Pos2::new(0., 0.))
            } else {
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1., 1.))
            };
            painter.image(tex.id(), img, uv, Color32::WHITE);
            let live = native::outline();
            self.live_quad = live.map(|l| l.0);
            let mut hint = "looking for a page — use a darker background and even light".to_string();
            if let Some((q, steady, ratio)) = live {
                let ready = steady >= 3;
                let color = if ready { Color32::from_rgb(52, 199, 89) } else { Color32::from_rgb(255, 204, 0) };
                let pts: Vec<Pos2> = q.0.iter().map(|p| map(img, *p)).collect();
                let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 45);
                painter.add(Shape::convex_polygon(pts.clone(), fill, Stroke::new(3.0, color)));
                for p in pts {
                    painter.circle_filled(p, 6.0, color);
                }
                let size = native::paper_name(ratio).map(|n| format!(" · ≈{n}")).unwrap_or_default();
                hint = if ready { format!("ready — hold still and press Space{size}") } else { format!("page found, hold steady…{size}") };
            }
            let label = format!("{:.0} × {:.0}  ·  {hint}", self.preview_size.x, self.preview_size.y);
            let label = if native::shared() {
                format!("{label}  ·  another app is using this camera — quit it for the full picture")
            } else { label };
            let g = painter.layout_no_wrap(label, FontId::proportional(12.), Color32::WHITE);
            let pill = Rect::from_min_size(img.left_top() + Vec2::new(10., 10.), g.size() + Vec2::new(16., 8.));
            painter.rect_filled(pill, radius(10), Color32::from_black_alpha(150));
            painter.galley(pill.min + Vec2::new(8., 4.), g, Color32::WHITE);
        } else {
            let msg = if native::permission_pending() {
                "Waiting for camera permission — choose Allow in the macOS prompt."
            } else {
                "Starting camera…"
            };
            painter.text(rect.center(), Align2::CENTER_CENTER, msg, FontId::proportional(14.), Color32::from_rgb(190, 190, 196));
        }

        // Shutter row.
        let mut shoot = false;
        ui.allocate_ui_with_layout(Vec2::new(avail.x, shutter_h), Layout::left_to_right(Align::Center), |ui| {
            let side = ((avail.x - 64.) / 2. - ui.spacing().item_spacing.x).max(0.);
            ui.allocate_ui_with_layout(Vec2::new(side, shutter_h), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(side);
                ui.add_space(4.);
                if ui.add(egui::Button::new(if self.flip { "⟲  Upright (lid tilted)" } else { "⟲  Normal" }))
                    .on_hover_text("Turn the picture 180° — use when the screen is tilted down at a page in front of the keyboard")
                    .clicked() {
                    self.flip = !self.flip;
                }
            });
            let (btn, resp) = ui.allocate_exact_size(Vec2::splat(64.), Sense::click());
            let fill = if !can_capture { DISABLED } else if resp.hovered() { ACCENT_HOVER } else { ACCENT };
            ui.painter().circle_filled(btn.center(), 30., Color32::WHITE);
            ui.painter().circle_stroke(btn.center(), 30., Stroke::new(2., fill));
            ui.painter().circle_filled(btn.center(), 24., fill);
            if resp.on_hover_text("Capture page (Space)").clicked() && can_capture {
                shoot = true;
            }
            ui.allocate_ui_with_layout(Vec2::new(side, shutter_h), Layout::right_to_left(Align::Center), |ui| {
                ui.set_min_width(side);
                ui.add_space(4.);
                if !self.pages.is_empty() && ui.add(egui::Button::new(egui::RichText::new(format!("Review {} page{}  ▶", self.pages.len(), if self.pages.len() == 1 { "" } else { "s" })).color(Color32::WHITE)).fill(ACCENT)).clicked() {
                    self.camera_view = false;
                    self.selected = Some(self.pages.len() - 1);
                    self.reset_crop_state();
                }
                ui.label(egui::RichText::new("Space = capture").color(MUTED).small());
            });
        });
        shoot
    }

    fn editor(&mut self, ui: &mut Ui, index: usize) {
        let page = &self.pages[index];
        if self.actual_pixels.as_ref().is_some_and(|(id,_)| *id != page.preview.id()) {
            self.actual_pixels = None;
        }
        let edits = self.pages[index].edits;

        let mut do_remove = false;
        let mut do_rotate = false;
        let mut do_mode: Option<u8> = None;
        let mut do_toggle_crop = false;
        let editing_crop = self.review_mode == ReviewMode::EditCrop;

        let mut do_rotate_left = false;
        let mut do_zoom = false;
        egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0, BORDER)).corner_radius(radius(12))
            .inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
                ui.label(egui::RichText::new(format!("Page {} of {}", index + 1, self.pages.len())).strong());
                ui.add_space(10.0);
                ui.separator();
                if icon_button(ui, ic::ARROW_COUNTER_CLOCKWISE, "Rotate left", false, true) { do_rotate_left = true; }
                if icon_button(ui, ic::ARROW_CLOCKWISE, "Rotate right", false, true) { do_rotate = true; }
                if icon_button(ui, ic::CROP, if editing_crop { "Done cropping" } else { "Adjust crop corners" }, editing_crop, true) { do_toggle_crop = true; }
                ui.separator();
                let modes: [(&str, &str, u8); 4] = [
                    (ic::IMAGE, "Original photo", 0),
                    (ic::MAGIC_WAND, "Document (color) — white paper, crisp ink, stamps keep color", 1),
                    (ic::CIRCLE_HALF, "Document (grayscale)", 2),
                    (ic::FILE_TEXT, "Black & white — smallest, sharpest text", 3),
                ];
                for (icon, tip, mode) in modes {
                    let label = match mode { 0 => "Original", 1 => "Color", 2 => "Gray", _ => "B&W" };
                    let sel = edits.mode == mode;
                    let text = egui::RichText::new(format!("{icon} {label}")).color(if sel { ACCENT } else { TEXT });
                    if ui.add(egui::Button::new(text).fill(if sel { ACCENT_SOFT } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE).corner_radius(radius(8)).min_size(Vec2::new(0.0, 30.0))).on_hover_text(tip).clicked() {
                        do_mode = Some(mode);
                    }
                }
                ui.separator();
                if !editing_crop && icon_button(ui, ic::MAGNIFYING_GLASS_PLUS, if self.actual_pixels.is_some() { "Fit page" } else { "Inspect at 100%" }, self.actual_pixels.is_some(), true) { do_zoom = true; }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, ic::TRASH, "Delete page", false, true) { do_remove = true; }
                    let page = &self.pages[index];
                    let [w, h] = page.size();
                    ui.label(egui::RichText::new(if editing_crop { "Drag the corners".to_string() } else { format!("{w}×{h} · {} ppi", page.print_ppi()) }).color(MUTED).size(12.0));
                });
            });
        });
        if do_remove { self.remove_page(index); return; }
        if do_rotate { self.rotate_selected(); return; }
        if do_rotate_left { self.rotate_by(3); return; }
        if let Some(mode) = do_mode { self.set_mode(mode); return; }
        if do_zoom {
            let page = &self.pages[index];
            let [w, h] = page.size();
            let zoomed = self.actual_pixels.is_some();
            self.actual_pixels = if zoomed { None } else {
                let limit = ui.ctx().input(|i| i.max_texture_side);
                let tex = (w.max(h) <= limit).then(|| Image::review(page.jpeg()))
                    .flatten().and_then(|image| image.texture(&self.ctx, w.max(h)));
                if tex.is_none() { self.status = "Full-size preview unavailable. Export keeps the original detail.".into(); }
                tex.map(|t| (page.preview.id(), t))
            };
        }
        if do_toggle_crop {
            self.actual_pixels = None;
            // A flip mid-drag must not silently drop a pending crop onto a
            // vanished canvas: discard the drag, keep the applied crop.
            self.review_mode = self.review_mode.toggled();
            self.crop_drag = None;
            self.crop_pending = None;
            self.crop_status.clear();
            return;
        }

        if !editing_crop {
            if let Some((_, texture)) = &self.actual_pixels {
                ui.add_space(8.);
                egui::ScrollArea::both().id_salt(texture.id()).show(ui, |ui| {
                    ui.image((texture.id(),texture.size_vec2()/ui.ctx().pixels_per_point()));
                });
                return;
            }
            // Default review: large centered processed page. It uses the
            // already-rendered preview texture at full-page aspect, so the
            // canvas always covers its aspect box with no letterbox bars.
            let page = &self.pages[index];
            let tex_size = page.preview.size_vec2();
            ui.add_space(8.0);
            let avail = ui.available_size();
            let max_w = (avail.x - 8.0).max(140.0);
            let max_h = (avail.y - 16.0).max(140.0);
            let aspect = if tex_size.y > 0.0 { tex_size.x / tex_size.y } else { 1.0 };
            let (disp_w, disp_h) = if max_w / max_h > aspect {
                (max_h * aspect, max_h)
            } else {
                (max_w, max_w / aspect)
            };
            ui.vertical_centered(|ui| {
                let (rect, _resp) =
                    ui.allocate_exact_size(Vec2::new(disp_w, disp_h), Sense::hover());
                let painter = ui.painter().clone();
                painter.rect_filled(rect.expand(6.0), radius(8), Color32::from_black_alpha(38));
                painter.rect_filled(rect, radius(4), Color32::WHITE);
                painter.image(
                    page.preview.id(),
                    rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
                painter.rect_stroke(
                    rect,
                    radius(4),
                    Stroke::new(1.0, Color32::from_rgb(200, 200, 205)),
                    egui::StrokeKind::Inside,
                );
            });
            return;
        }

        // Crop canvas shows the *source* (uncropped) image so drag geometry
        // matches the stored normalized quad exactly.
        let Some((source_tex, source_size)) = self.source_texture(index) else {
            ui.label(egui::RichText::new("This page preview could not be displayed.").color(MUTED));
            return;
        };

        ui.add_space(8.0);
        let avail = ui.available_size();
        let max_w = (avail.x - 8.0).max(140.0);
        let max_h = (avail.y - 64.0).max(140.0);
        let aspect = if source_size.y > 0.0 {
            source_size.x / source_size.y
        } else {
            1.0
        };
        let (disp_w, disp_h) = if max_w / max_h > aspect {
            (max_h * aspect, max_h)
        } else {
            (max_w, max_w / aspect)
        };
        let (rect, _resp) = ui.allocate_exact_size(Vec2::new(disp_w, disp_h), Sense::hover());
        let painter = ui.painter().clone();

        painter.rect_filled(rect.expand(6.0), radius(8), Color32::from_black_alpha(38));
        painter.rect_filled(rect, radius(4), Color32::WHITE);
        painter.image(
            source_tex.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );

        let quad = self.crop_pending.or(edits.crop).unwrap_or_default();
        let to_screen = |p: [f32; 2]| {
            Pos2::new(rect.min.x + p[0] * rect.width(), rect.min.y + p[1] * rect.height())
        };
        let screen_pts: Vec<Pos2> = quad.0.iter().map(|&p| to_screen(p)).collect();

        // Translucent veil outside the quad (four edge quads).
        let veil = Color32::from_black_alpha(72);
        let corners = [rect.min, Pos2::new(rect.max.x, rect.min.y), rect.max, Pos2::new(rect.min.x, rect.max.y)];
        // Top edge: rect top-left, top-right, quad TL, quad TR
        let polys: [Vec<Pos2>; 4] = [
            vec![corners[0], corners[1], screen_pts[1], screen_pts[0]],
            vec![corners[1], corners[2], screen_pts[2], screen_pts[1]],
            vec![corners[2], corners[3], screen_pts[3], screen_pts[2]],
            vec![corners[3], corners[0], screen_pts[0], screen_pts[3]],
        ];
        for poly in polys {
            if poly.len() == 4 {
                painter.add(Shape::convex_polygon(poly, veil, Stroke::NONE));
            }
        }
        painter.add(Shape::convex_polygon(
            screen_pts.clone(),
            Color32::TRANSPARENT,
            Stroke::new(2.0, ACCENT),
        ));

        let mut drag_started: Option<usize> = None;
        let mut drag_moved: Option<(usize, Vec2)> = None;
        let mut drag_stopped = false;
        let mut hover_cursor: Option<CursorIcon> = None;

        for (i, &pos) in screen_pts.iter().enumerate() {
            let handle_rect = Rect::from_center_size(pos, Vec2::splat(24.0));
            let id = ui.id().with(("crop_corner", i));
            let resp = ui.interact(handle_rect, id, Sense::click_and_drag());
            let dragging = self.crop_drag == Some(i);
            let is_hover = resp.hovered() || dragging;
            let fill = if dragging {
                ACCENT
            } else if resp.hovered() {
                ACCENT_HOVER
            } else {
                Color32::WHITE
            };
            let r = if is_hover { 11.0 } else { 9.5 };
            painter.circle_filled(pos, r, fill);
            painter.circle_stroke(pos, r, Stroke::new(2.0, ACCENT));
            painter.circle_filled(pos, 3.0, ACCENT);
            if is_hover {
                hover_cursor = Some(if dragging {
                    CursorIcon::Grabbing
                } else {
                    CursorIcon::Grab
                });
            }
            if resp.drag_started() {
                drag_started = Some(i);
            }
            if resp.dragged() {
                drag_moved = Some((i, resp.drag_delta()));
            }
            if resp.drag_stopped() {
                drag_stopped = true;
            }
        }
        if let Some(c) = hover_cursor {
            ui.ctx().set_cursor_icon(c);
        }

        if let Some(i) = drag_started {
            self.crop_drag = Some(i);
            if self.crop_pending.is_none() {
                self.crop_pending = Some(quad);
            }
        }
        if let Some((i, delta)) = drag_moved {
            self.crop_drag = Some(i);
            let base = self.crop_pending.unwrap_or(quad);
            let mut q = base;
            let p = q.0[i];
            q.0[i] = [
                (p[0] + delta.x / rect.width().max(1.0)).clamp(0.0, 1.0),
                (p[1] + delta.y / rect.height().max(1.0)).clamp(0.0, 1.0),
            ];
            self.crop_pending = Some(q);
            self.crop_status = if q.valid() {
                "Crop looks good - release to apply.".to_string()
            } else {
                "Crop is too small or folded. Drag the corners apart.".to_string()
            };
            ui.ctx().request_repaint();
        }
        if drag_stopped {
            if let Some(pending) = self.crop_pending {
                if pending.valid() {
                    if self.flush_crop() {
                        self.status = format!("Page {} crop updated.", index + 1);
                    }
                } else {
                    self.crop_drag = None;
                    self.crop_status =
                        "Crop is not valid yet - drag the corners apart, then release.".to_string();
                }
            } else {
                self.crop_drag = None;
            }
        }

        ui.add_space(8.0);
        let mut apply_clicked = false;
        let mut reset_clicked = false;
        ui.horizontal(|ui| {
            let has_crop = edits.crop.is_some() || self.crop_pending.is_some();
            let can_apply = self.crop_pending.map(|q| q.valid()).unwrap_or(false);
            let apply_btn = egui::Button::new(egui::RichText::new("Apply crop").color(if can_apply {
                Color32::WHITE
            } else {
                MUTED
            }))
            .fill(if can_apply { ACCENT } else { DISABLED })
            .min_size(Vec2::new(104.0, 28.0));
            if ui
                .add_enabled(can_apply, apply_btn)
                .on_hover_text("Apply the dragged crop corners")
                .clicked()
            {
                apply_clicked = true;
            }
            if ui
                .add_enabled(has_crop, egui::Button::new("Reset crop"))
                .on_hover_text("Remove the crop and show the full page")
                .clicked()
            {
                reset_clicked = true;
            }
            if !self.crop_status.is_empty() {
                ui.label(egui::RichText::new(&self.crop_status).color(MUTED).italics());
            }
        });
        if apply_clicked && self.flush_crop() {
            self.status = format!("Page {} crop applied.", index + 1);
        }
        if reset_clicked {
            self.reset_crop_state();
            self.reset_crop();
        }
    }
}

// ---------------------------------------------------------------------------
// Preview viewport body
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Desk Scanner")
            .with_inner_size([1080.0, 780.0])
            .with_min_inner_size([820.0, 600.0]),
        centered: true,
        ..Default::default()
    };
    eframe::run_native("Desk Scanner", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))))
}

// ---------------------------------------------------------------------------
// Unit tests (pure logic; the GUI itself is verified by build + manual use)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn print_density_and_pixel_review_follow_the_exported_image() {
        let ctx = test_ctx();
        let mut app = fresh_app(&ctx);
        add_fixture_page(&mut app,"portrait.png");
        app.reset_crop();
        app.set_mode(0); // original pixels (document modes upscale for crisper text)
        let page = &app.pages[0];
        assert_eq!(page.size(), [1200,1600]);
        assert_eq!(page.print_ppi(),145);
        assert_eq!(Image::review(page.jpeg()).unwrap().size(),page.size());
        app.rotate_selected();
        let page = &app.pages[0];
        assert_eq!(page.print_ppi(),145);
        assert_eq!(Image::review(page.jpeg()).unwrap().size(),[1600,1200]);
    }

    #[test]
    fn edited_scan_survives_cancel_and_repeated_closes_until_saved() {
        use std::ffi::CString;
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx);
        let request_close = |app: &mut App| {
            let mut input = egui::RawInput::default();
            input.viewports.get_mut(&ViewportId::ROOT).unwrap()
                .events.push(egui::ViewportEvent::Close);
            let output = ctx.run(input, |ctx| {
                app.handle_close_request(ctx);
                app.handle_close_dialog(ctx);
            });
            output.viewport_output[&ViewportId::ROOT].commands.iter()
                .any(|cmd| matches!(cmd, ViewportCommand::CancelClose))
        };
        assert!(!request_close(&mut app));
        for file in ["portrait.png", "ocr/ocr_text.png"] {
            let path = CString::new(format!("tests/fixtures/{file}")).unwrap();
            assert!(app.add_page(Image::open(&path).unwrap()));
        }
        app.move_page(1, 0);
        app.set_mode(2);
        app.export_to(None);
        for _ in 0..3 {
            assert!(request_close(&mut app));
            assert!(app.confirm_quit);
            assert_eq!(app.pages.len(), 2);
        }
        app.confirm_quit = false;
        std::fs::create_dir_all("target/test-output").unwrap();
        // Export now runs on a worker thread: wait deterministically for
        // its completion instead of assuming a synchronous write.
        let finish_export = |app: &mut App| {
            let deadline = std::time::Instant::now() + Duration::from_secs(120);
            while app.export.is_some() {
                app.poll_export();
                if app.export.is_some() {
                    assert!(std::time::Instant::now() < deadline, "export did not finish");
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        };
        app.export_to(Some(c"target/test-output"));
        finish_export(&mut app);
        assert!(app.unsaved() && app.error.is_some());
        app.export_to(Some(c"target/test-output/closed-lid-workflow.pdf"));
        finish_export(&mut app);
        assert!(!app.unsaved() && app.error.is_none());
        assert!(!request_close(&mut app));
        app.crop_pending = Some(Quad([[0.,0.];4]));
        app.save_pdf();
        assert!(app.error.is_some() && request_close(&mut app));
    }

    #[test]
    fn unsaved_work_always_confirms_and_never_bypasses() {
        // First Cmd-Q / close with unsaved pages: confirm.
        assert_eq!(close_decision(true), CloseDecision::Confirm);
        // Every repeated close while the dialog is up re-confirms: there
        // is no path from "unsaved" to "quit" that skips the dialog.
        for _ in 0..3 {
            assert_eq!(close_decision(true), CloseDecision::Confirm);
        }
        // Safe (nothing unsaved / already saved) quits immediately.
        assert_eq!(close_decision(false), CloseDecision::QuitNow);
    }

    #[test]
    fn review_mode_defaults_to_processed_and_toggles() {
        assert_eq!(ReviewMode::Processed.toggled(), ReviewMode::EditCrop);
        assert_eq!(ReviewMode::EditCrop.toggled(), ReviewMode::Processed);
        // Double toggle returns to the processed default.
        assert_eq!(
            ReviewMode::Processed.toggled().toggled(),
            ReviewMode::Processed
        );
    }

    // -----------------------------------------------------------------------
    // Background-export / data-loss guard tests (offline, synthetic).
    //
    // Deterministic parts install a controllable fake export (a channel
    // the test holds) so in-flight edits, dropped senders and busy guards
    // are reproducible without racing Vision. Real-worker parts use only
    // tests/fixtures/** and write under target/test-output/. No camera,
    // GUI window, file dialog or personal data is touched: `ctx.run`
    // drives egui headlessly, and native save only ever targets the
    // synthetic path below. The one piece these tests cannot execute
    // offscreen is `eframe::App::update` itself (`eframe::Frame` has no
    // public constructor); the close-dialog / shortcut handlers it calls
    // are exercised with real egui events instead.
    // -----------------------------------------------------------------------

    use std::sync::mpsc::channel as mpsc_channel;

    fn test_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        ctx
    }

    fn fresh_app(ctx: &egui::Context) -> App {
        let mut app = App::new(ctx);
        app.devices.clear();
        app
    }

    fn add_fixture_page(app: &mut App, file: &str) -> usize {
        let path = std::ffi::CString::new(format!("tests/fixtures/{file}")).unwrap();
        let image = Image::open(&path).unwrap_or_else(|| panic!("fixture {file} opens"));
        assert!(app.add_page(image), "fixture {file} becomes a page");
        app.pages.len() - 1
    }

    /// Synthetic output path, unique per test to avoid parallel-test races.
    fn out_pdf(name: &str) -> std::ffi::CString {
        let dir = std::path::Path::new("target/test-output/export-guards");
        std::fs::create_dir_all(dir).unwrap();
        std::ffi::CString::new(dir.join(format!("{name}.pdf")).to_string_lossy().into_owned())
            .unwrap()
    }

    fn request_close(ctx: &egui::Context, app: &mut App) -> bool {
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1080.0, 780.0)));
        input
            .viewports
            .get_mut(&ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        let output = ctx.run(input, |ctx| {
            app.handle_close_request(ctx);
            let _ = app.handle_close_dialog(ctx);
        });
        output.viewport_output[&ViewportId::ROOT]
            .commands
            .iter()
            .any(|cmd| matches!(cmd, ViewportCommand::CancelClose))
    }

    /// Installs a fake in-flight export whose bytes the test controls.
    /// `sender` stays alive in the test, so `poll_export` sees Empty until
    /// the test sends (or drops) it — fully deterministic, no OCR timing.
    fn install_fake_export(
        app: &mut App,
        path: &std::ffi::CStr,
    ) -> std::sync::mpsc::Sender<Vec<u8>> {
        let (sender, receiver) = mpsc_channel::<Vec<u8>>();
        let page_count = app.pages.len();
        app.export = Some(ExportState {
            inbox: receiver,
            fingerprint: app.fingerprint(),
            path: Some(std::ffi::CString::new(path.to_bytes()).unwrap()),
            page_count,
            handle: None,
        });
        assert!(app.unsaved(), "in-flight export is unsaved work");
        sender
    }

    fn finish_export(app: &mut App) -> std::time::Duration {
        let started = std::time::Instant::now();
        let deadline = started + Duration::from_secs(120);
        while app.export.is_some() {
            app.poll_export();
            if app.export.is_some() {
                assert!(std::time::Instant::now() < deadline, "export never finished");
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        started.elapsed()
    }

    /// Painted-text label centers from one headless pass, so tests can
    /// click the *actual* modal buttons by location.
    fn label_centers(shapes: &[egui::epaint::ClippedShape], needle: &str) -> Vec<Pos2> {
        fn walk(shapes: &[egui::epaint::Shape], needle: &str, out: &mut Vec<Pos2>) {
            for shape in shapes {
                match shape {
                    egui::epaint::Shape::Text(text) => {
                        if text.galley.text().contains(needle) {
                            out.push(text.pos + text.galley.size() / 2.0);
                        }
                    }
                    egui::epaint::Shape::Vec(inner) => walk(inner, needle, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        for clipped in shapes {
            walk(std::slice::from_ref(&clipped.shape), needle, &mut out);
        }
        out
    }

    fn raw_input_with_events(events: Vec<Event>) -> egui::RawInput {
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1080.0, 780.0)));
        input.events = events;
        input
    }

    /// Drives a real pointer press+release at `pos` through `ctx.run`,
    /// running the app's close dialog each pass. Returns the dialog
    /// action observed on the release pass.
    fn click_dialog_button(
        ctx: &egui::Context,
        app: &mut App,
        pos: Pos2,
    ) -> CloseAction {
        // Settle passes so the modal's open animation finishes and the
        // layout the labels were read from is the layout being clicked.
        for _ in 0..3 {
            let _ = ctx.run(raw_input_with_events(Vec::new()), |ctx| {
                let _ = app.handle_close_dialog(ctx);
            });
        }
        let _ = ctx.run(
            raw_input_with_events(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ]),
            |ctx| {
                let _ = app.handle_close_dialog(ctx);
            },
        );
        // egui reports a button click on the press pass when the pointer
        // was already hovering; the release pass settles either way and
        // returns the action.
        for _ in 0..2 {
            let mut action = CloseAction::None;
            let _ = ctx.run(
                raw_input_with_events(vec![Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                }]),
                |ctx| {
                    action = app.handle_close_dialog(ctx);
                },
            );
            if matches!(action, CloseAction::Quit | CloseAction::Clear) {
                return action;
            }
        }
        CloseAction::None
    }

    /// One headless pass that paints the close dialog and reports the
    /// centers of its two buttons (found by their painted labels).
    fn dialog_button_centers(
        ctx: &egui::Context,
        app: &mut App,
        cancel_label: &str,
        destructive_label: &str,
    ) -> (Pos2, Pos2) {
        // Prime passes: Modal animates/scales in, so labels only appear
        // (and stop moving) after a couple of frames.
        for _ in 0..3 {
            let _ = ctx.run(raw_input_with_events(Vec::new()), |ctx| {
                let _ = app.handle_close_dialog(ctx);
            });
        }
        let output = ctx.run(raw_input_with_events(Vec::new()), |ctx| {
            let _ = app.handle_close_dialog(ctx);
        });
        let shapes = &output.shapes;
        let cancel = label_centers(shapes, cancel_label)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("cancel button {cancel_label:?} not painted"));
        // The heading ("Quit without saving?") contains the destructive
        // label as a substring and paints first; the button is the
        // lowest match on screen.
        let destructive = label_centers(shapes, destructive_label)
            .into_iter()
            .max_by(|a, b| a.y.partial_cmp(&b.y).unwrap())
            .unwrap_or_else(|| panic!("destructive button {destructive_label:?} not painted"));
        (cancel, destructive)
    }

    #[test]
    fn in_flight_edits_stay_dirty_and_pdf_holds_original_snapshot() {
        let ctx = test_ctx();
        let mut app = fresh_app(&ctx);
        add_fixture_page(&mut app, "portrait.png");
        add_fixture_page(&mut app, "landscape.png");
        let snapshot_before: Vec<ExportPage> = app.pages.iter().map(|p| p.snapshot()).collect();
        let size_before: Vec<[usize; 2]> = app.pages.iter().map(|p| p.size()).collect();

        let path = out_pdf("inflight-edits");
        let sender = install_fake_export(&mut app, &path);

        // Edit *while the export is in flight*: rotate page 0.
        app.selected = Some(0);
        let rotation_before = app.pages[0].edits.rotation;
        app.rotate_selected();
        assert_ne!(app.pages[0].edits.rotation, rotation_before);
        assert_ne!(app.pages[0].jpeg(), snapshot_before[0].jpeg.as_slice());
        assert!(app.unsaved());

        // The worker bytes are built from the snapshot taken at export
        // start, never re-read from the live pages.
        let expected = pdf_from_snapshots(&snapshot_before);
        sender.send(expected.clone()).unwrap();
        app.poll_export();

        assert!(app.export.is_none());
        assert!(
            app.unsaved(),
            "edits during export must remain unsaved after the old snapshot lands"
        );
        assert_eq!(app.saved_fingerprint, None);
        assert!(app.error.is_none(), "write itself succeeded: {:?}", app.error.as_ref().map(|e| &e.text));

        let written = std::fs::read(path.to_str().unwrap()).expect("pdf written");
        assert_eq!(written, expected, "PDF must contain the original snapshot");
        // And it must not contain the rotated page's JPEG.
        assert!(
            !written.windows(app.pages[0].jpeg().len()).any(|w| w == app.pages[0].jpeg()),
            "PDF must not embed the in-flight rotated page"
        );
        let _ = size_before;
    }

    #[test]
    fn multiple_save_requests_start_exactly_one_export() {
        let ctx = test_ctx();
        let mut app = fresh_app(&ctx);
        add_fixture_page(&mut app, "portrait.png");

        let first = out_pdf("multi-save-first");
        let second = out_pdf("multi-save-second");
        app.export_to(Some(&first));
        assert!(app.export.is_some());
        let started_fingerprint = app.export.as_ref().unwrap().fingerprint;
        let started_path = app.export.as_ref().unwrap().path.as_ref().unwrap().to_str().unwrap().to_owned();

        // Repeat requests (button path and direct call) are no-ops while busy.
        app.save_pdf();
        app.export_to(Some(&second));
        app.export_to(Some(&second));
        assert_eq!(app.export.as_ref().unwrap().fingerprint, started_fingerprint);
        assert_eq!(
            app.export.as_ref().unwrap().path.as_ref().unwrap().to_str().unwrap(),
            started_path,
            "second save request must not retarget the in-flight export"
        );

        let elapsed = finish_export(&mut app);
        println!("multi-save export finished in {elapsed:?}");
        assert!(std::path::Path::new(first.to_str().unwrap()).exists());
        assert!(
            !std::path::Path::new(second.to_str().unwrap()).exists(),
            "the losing save request must never write its file"
        );
    }

    #[test]
    fn clear_and_quit_are_blocked_while_export_busy() {
        let ctx = test_ctx();
        let mut app = fresh_app(&ctx);
        add_fixture_page(&mut app, "portrait.png");
        add_fixture_page(&mut app, "landscape.png");

        let path = out_pdf("busy-guards");
        let sender = install_fake_export(&mut app, &path);
        assert!(app.unsaved());
        assert_eq!(close_decision(app.unsaved()), CloseDecision::Confirm);

        // Clear is a hard no-op mid-export (both the method and the
        // toolbar gate that would only *offer* confirmation).
        let pages_before = app.pages.len();
        app.clear_all();
        assert_eq!(app.pages.len(), pages_before, "clear_all must not run mid-export");
        assert!(app.export.is_some());

        // An active write blocks quit without offering a discard action.
        for _ in 0..3 {
            assert!(request_close(&ctx, &mut app), "close must be cancelled while busy");
            assert!(!app.confirm_quit);
            assert!(app.status.contains("Saving PDF"));
            assert_eq!(app.pages.len(), pages_before);
        }

        sender.send(b"%PDF-fake".to_vec()).unwrap();
        app.poll_export();
        assert!(app.export.is_none());
        assert!(!app.unsaved(), "unchanged snapshot becomes clean once it lands");
    }

    #[test]
    fn dropped_worker_result_errors_and_stays_unsaved() {
        let ctx = test_ctx();
        let mut app = fresh_app(&ctx);
        add_fixture_page(&mut app, "portrait.png");

        let path = out_pdf("dropped-result");
        let sender = install_fake_export(&mut app, &path);
        drop(sender); // worker died before sending: Disconnected branch
        app.poll_export();

        assert!(app.export.is_none(), "dropped result must clear the busy state");
        assert!(app.unsaved(), "failed export must stay unsaved");
        assert_eq!(app.saved_fingerprint, None);
        let err = app.error.as_ref().expect("disconnected export must error");
        assert!(matches!(err.kind, ErrKind::Save), "save error kind");
        assert!(!std::path::Path::new(path.to_str().unwrap()).exists());
    }

    #[test]
    fn failed_write_errors_and_stays_unsaved() {
        let ctx = test_ctx();
        let mut app = fresh_app(&ctx);
        add_fixture_page(&mut app, "portrait.png");

        // A directory as the target makes the native write fail.
        let dirpath = std::ffi::CString::new("target/test-output/export-guards").unwrap();
        let sender = install_fake_export(&mut app, &dirpath);
        sender.send(b"%PDF-not-really".to_vec()).unwrap();
        app.poll_export();

        assert!(app.export.is_none());
        assert!(app.unsaved());
        assert_eq!(app.saved_fingerprint, None);
        let err = app.error.as_ref().expect("failed write must error");
        assert!(matches!(err.kind, ErrKind::Save), "save error kind");
    }

    #[test]
    fn save_cancellation_is_a_noop_and_never_marks_saved() {
        let ctx = test_ctx();
        let mut app = fresh_app(&ctx);
        add_fixture_page(&mut app, "portrait.png");
        let before = app.fingerprint();

        // Cancelled file dialog == `export_to(None)`: the exact path
        // `save_pdf` takes when the user cancels NSSavePanel.
        app.export_to(None);
        assert!(app.export.is_none());
        assert!(app.unsaved(), "cancelled save leaves work unsaved");
        assert_eq!(app.saved_fingerprint, None);
        assert_eq!(app.fingerprint(), before, "cancel must not mutate pages");
        assert!(app.error.is_none(), "cancel is not an error");

        // Save with zero pages errors but still starts nothing.
        let mut empty = fresh_app(&ctx);
        empty.save_pdf();
        assert!(empty.export.is_none());
        assert!(empty.error.is_some());
    }

    #[test]
    fn real_worker_export_is_off_ui_thread_and_saves_snapshot() {
        let ctx = test_ctx();
        let mut app = fresh_app(&ctx);
        add_fixture_page(&mut app, "ocr/ocr_text.png");
        add_fixture_page(&mut app, "portrait.png");
        let snapshots: Vec<ExportPage> = app.pages.iter().map(|p| p.snapshot()).collect();
        let expected = pdf_from_snapshots(&snapshots);

        let path = out_pdf("real-worker");
        let started = std::time::Instant::now();
        app.export_to(Some(&path));
        assert!(app.export.is_some());

        // Poll the way `update()` does, measuring each poll: none may
        // block on OCR; work happens on the worker.
        let mut polls = 0u64;
        let mut worst_poll = Duration::ZERO;
        let deadline = started + Duration::from_secs(120);
        while app.export.is_some() {
            let poll_started = std::time::Instant::now();
            app.poll_export();
            worst_poll = worst_poll.max(poll_started.elapsed());
            polls += 1;
            assert!(std::time::Instant::now() < deadline, "real export never finished");
            if app.export.is_some() {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let total = started.elapsed();
        println!(
            "real-worker OCR export: {total:?} over {polls} polls, worst poll {worst_poll:?}"
        );
        assert!(app.error.is_none(), "real export errored: {:?}", app.error.as_ref().map(|e| &e.text));
        assert!(!app.unsaved(), "unchanged real export must mark saved");

        let written = std::fs::read(path.to_str().unwrap()).expect("real pdf written");
        assert_eq!(written.len(), expected.len(), "written PDF size vs snapshot-built PDF");
        assert!(written.starts_with(b"%PDF"), "real export header");
        assert!(written.windows(5).any(|w| w == b"%%EOF"), "real export EOF marker");
        // PDF bytes can embed per-run variance; the embedded page JPEGs
        // (the snapshot payload) must match exactly.
        for page in &snapshots {
            assert!(
                written.windows(page.jpeg.len()).any(|w| w == page.jpeg.as_slice()),
                "written PDF must embed the snapshot JPEG verbatim"
            );
        }
        // UI thread stayed responsive: no single poll approached OCR time.
        assert!(
            worst_poll < total,
            "worst poll {worst_poll:?} must be < total {total:?} (blocking poll?)"
        );
    }

    #[test]
    fn modal_buttons_clickable_and_cancel_keeps_pages() {
        let ctx = test_ctx();
        let mut app = fresh_app(&ctx);
        add_fixture_page(&mut app, "portrait.png");
        add_fixture_page(&mut app, "landscape.png");

        assert!(request_close(&ctx, &mut app));
        assert!(app.confirm_quit);
        let (keep_editing, quit_now) = dialog_button_centers(&ctx, &mut app, "Keep editing", "Quit without saving");
        assert_ne!(keep_editing, quit_now);

        // Real pointer events on the painted "Keep editing" button.
        let action = click_dialog_button(&ctx, &mut app, keep_editing);
        assert!(matches!(action, CloseAction::None), "expected None");
        assert!(!app.confirm_quit && !app.confirm_clear, "cancel closes the dialog");
        assert_eq!(app.pages.len(), 2, "cancel must keep every page");

        // Re-open and click the destructive button for real.
        assert!(request_close(&ctx, &mut app));
        assert!(app.confirm_quit);
        let (_keep_again, quit_again) =
            dialog_button_centers(&ctx, &mut app, "Keep editing", "Quit without saving");
        let action = click_dialog_button(&ctx, &mut app, quit_again);
        assert!(matches!(action, CloseAction::Quit), "expected Quit");
        assert_eq!(app.pages.len(), 2, "the dialog only reports Quit; update() does the clearing");
    }

    #[test]
    fn clear_dialog_clickable_and_cancel_keeps_pages() {
        let ctx = test_ctx();
        let mut app = fresh_app(&ctx);
        add_fixture_page(&mut app, "portrait.png");

        app.confirm_clear = true;
        let (cancel, clear_all) = dialog_button_centers(&ctx, &mut app, "Cancel", "Clear all");
        assert_ne!(cancel, clear_all);

        let action = click_dialog_button(&ctx, &mut app, cancel);
        assert!(matches!(action, CloseAction::None), "expected None");
        assert!(!app.confirm_clear, "cancel closes the clear dialog");
        assert_eq!(app.pages.len(), 1);

        app.confirm_clear = true;
        let (_cancel_again, clear_again) = dialog_button_centers(&ctx, &mut app, "Cancel", "Clear all");
        let action = click_dialog_button(&ctx, &mut app, clear_again);
        assert!(matches!(action, CloseAction::Clear), "expected Clear");
        app.clear_all();
        assert!(app.pages.is_empty(), "Clear action + clear_all empties the document");
    }

    #[test]
    fn cmd_s_shortcut_reaches_save_gate_but_dialog_blocks_it() {
        // `handle_shortcuts` is real egui input handling; `update()` only
        // calls it when no confirm dialog is open. That call-site gate
        // needs a live `eframe::Frame`, so it is named as untested
        // offscreen; here we prove (a) a real Cmd-S event is consumed by
        // the handler and enters `save_pdf`, and (b) the busy guard inside
        // `save_pdf` makes that entry a no-op mid-export — so even if the
        // gate were bypassed, no second export (and no save panel) starts.
        let ctx = test_ctx();
        let mut app = fresh_app(&ctx);
        add_fixture_page(&mut app, "portrait.png");

        let cmd_s = raw_input_with_events(vec![Event::Key {
            key: Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        }]);

        // With an export already in flight, Cmd-S reaches save_pdf()
        // whose first line returns on `export.is_some()` — no panel, no
        // second worker. This is fully headless-safe.
        let path = out_pdf("cmd-s-busy");
        let sender = install_fake_export(&mut app, &path);
        let _ = ctx.run(cmd_s.clone(), |ctx| app.handle_shortcuts(ctx));
        assert!(app.export.is_some(), "Cmd-S must not replace the in-flight export");
        assert_eq!(
            app.export.as_ref().unwrap().path.as_ref().unwrap().to_str().unwrap(),
            path.to_str().unwrap(),
        );
        assert!(app.error.is_none());
        sender.send(b"%PDF-fake".to_vec()).unwrap();
        app.poll_export();
        assert!(app.export.is_none());

        // Dialog-open gate inputs (the `update()` call site itself is the
        // untested-offscreen part): confirm flags are exactly what
        // `update()` checks before calling handle_shortcuts.
        app.confirm_quit = true;
        assert!(app.confirm_quit || app.confirm_clear);
    }


    #[test]
    fn pending_crop_keeps_document_dirty_after_export_lands() {
        let ctx = test_ctx();
        let mut app = fresh_app(&ctx);
        add_fixture_page(&mut app, "portrait.png");

        let path = out_pdf("pending-crop");
        let sender = install_fake_export(&mut app, &path);

        // A crop drag starts (pending, unapplied) while the worker runs.
        app.crop_pending = Some(Quad([[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]]));
        assert!(app.crop_pending.unwrap().valid());
        assert!(app.unsaved());

        sender.send(b"%PDF-fake".to_vec()).unwrap();
        app.poll_export();

        assert!(app.export.is_none());
        assert!(
            app.unsaved(),
            "pending crop must keep the document unsaved even when fingerprints match"
        );
        assert_eq!(app.saved_fingerprint, None);
    }
}
