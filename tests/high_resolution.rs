//! High-resolution preservation tests (synthetic fixtures only).
//!
//! Pipeline under test, all on generated fixtures
//! (tests/fixtures/highres/, see tests/generate_high_res_fixtures.py) --
//! no camera, no private data, no network:
//! native image load (ImageIO thumbnail-with-transform, EXIF applied) ->
//! Vision document detection (bounded analysis copy) -> process_page
//! crop/rotate/enhance at full resolution -> high-quality JPEG encode ->
//! document::pdf() embedding -> verified externally with Poppler
//! (pdfimages for the embedded raster's true pixel dimensions,
//! pdftoppm for rendered detail, pdftotext for the OCR text layer).
//!
//! Contract pinned here:
//!  - Originals up to 8192px on the longest side survive import, editing
//!    and PDF export at native size. Nothing is ever upscaled.
//!  - An image above the cap comes back at exactly the cap.
//!  - EXIF orientation is applied on load (stored portrait -> displayed
//!    landscape), and process_page rotation/crop stay full-resolution.
//!  - Vision detection and OCR still work on large images (via smaller
//!    analysis copies) and scale their normalized results to the final
//!    full-resolution page.
//!
//! Run: cargo test --release --locked --test high_resolution
//! Artifacts are left under target/test-output/high_resolution/.

#[path = "../src/document.rs"]
mod document;
#[path = "../src/native.rs"]
mod native;

use document::{pdf, recognize, Edits, Page, Quad};
use eframe::egui::Context;
use native::Image;
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;

// native.rs needs Quad at the crate root (crate::Quad), mirroring main.rs.
#[allow(unused_imports)]
use document::Quad as _RootQuad;

/// Shared safety cap (native.m kMaxImageSide). Must match: the tests pin
/// the contract, native.m enforces it.
const MAX_SIDE: usize = 8192;

static INIT: Once = Once::new();

fn init() {
    INIT.call_once(|| {
        let _ = native::cameras();
    });
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("highres")
        .join(name)
}

fn open_fixture(name: &str) -> Image {
    init();
    let path = fixture(name);
    let cs = CString::new(path.to_str().expect("fixture path is utf-8")).expect("no nul");
    Image::open(&cs).unwrap_or_else(|| panic!("fixture {name} should open"))
}

fn outdir(test: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("test-output")
        .join("high_resolution")
        .join(test);
    std::fs::create_dir_all(&dir).expect("create outdir");
    dir
}

// ---------------------------------------------------------------------------
// Poppler oracle helpers
// ---------------------------------------------------------------------------

/// Run pdfimages -list and return every image row as (width, height):
/// the embedded raster's true pixel dimensions, independent of the page
/// box it is drawn into. This is the ground truth for "preserved".
fn embedded_images(pdf_path: &Path) -> Vec<(usize, usize)> {
    let out = Command::new("pdfimages")
        .args(["-list"])
        .arg(pdf_path)
        .output()
        .expect("spawn pdfimages (install poppler to run these tests)");
    assert!(
        out.status.success(),
        "pdfimages failed on {}: {}",
        pdf_path.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    let mut images = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        // Data rows: page num type width height ... ; skip the header.
        if cols.len() >= 5
            && cols[0].parse::<usize>().is_ok()
            && cols[2] != "width"
        {
            if let (Ok(w), Ok(h)) = (cols[3].parse::<usize>(), cols[4].parse::<usize>()) {
                images.push((w, h));
            }
        }
    }
    images
}

/// Run pdfinfo and return (page count, per-page (w,h) in points).
fn pdfinfo(pdf_path: &Path) -> (usize, Vec<(f64, f64)>) {
    let run = |args: &[&str]| -> String {
        let out = Command::new("pdfinfo")
            .args(args)
            .arg(pdf_path)
            .output()
            .expect("spawn pdfinfo (install poppler to run these tests)");
        assert!(
            out.status.success(),
            "pdfinfo failed on {}: {}",
            pdf_path.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let summary = run(&[]);
    let pages = summary
        .lines()
        .find_map(|l| l.trim().strip_prefix("Pages:"))
        .and_then(|r| r.trim().parse::<usize>().ok())
        .expect("pdfinfo Pages:");
    let detail = run(&["-f", "1", "-l", &pages.to_string()]);
    let mut sizes: Vec<(f64, f64)> = Vec::new();
    for line in detail.lines() {
        if line.contains("size:") {
            let after = line.split("size:").nth(1).unwrap_or("");
            let nums: Vec<f64> = after.split_whitespace().filter_map(|t| t.parse::<f64>().ok()).collect();
            if nums.len() >= 2 {
                sizes.push((nums[0], nums[1]));
            }
        }
    }
    (pages, sizes)
}

struct Ppm {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

impl Ppm {
    fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.w + x) * 3;
        [self.px[i], self.px[i + 1], self.px[i + 2]]
    }
}

/// Minimal binary PPM (P6) reader -- pdftoppm's default output.
fn read_ppm(path: &Path) -> Ppm {
    let data = std::fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut tokens: Vec<String> = Vec::new();
    let mut i = 0usize;
    while tokens.len() < 4 {
        while i < data.len() {
            match data[i] {
                b'#' => {
                    while i < data.len() && data[i] != b'\n' {
                        i += 1;
                    }
                }
                b if b.is_ascii_whitespace() => i += 1,
                _ => break,
            }
        }
        let start = i;
        while i < data.len() && !data[i].is_ascii_whitespace() {
            i += 1;
        }
        assert!(i > start, "malformed PPM header in {}", path.display());
        tokens.push(String::from_utf8_lossy(&data[start..i]).into_owned());
    }
    assert_eq!(tokens[0], "P6", "expected binary PPM, got {}", tokens[0]);
    let w: usize = tokens[1].parse().expect("ppm width");
    let h: usize = tokens[2].parse().expect("ppm height");
    i += 1;
    let need = w * h * 3;
    Ppm { w, h, px: data[i..i + need].to_vec() }
}

/// Sample the rendered page at image-relative coordinates, mirroring the
/// centred letterbox fit document::pdf performs. fx/fy are fractions
/// across the source image.
fn image_pixel(ppm: &Ppm, iw: usize, ih: usize, fx: f64, fy: f64) -> [u8; 3] {
    let (pw, ph) = (ppm.w as f64, ppm.h as f64);
    let scale = (pw / iw as f64).min(ph / ih as f64);
    let (dw, dh) = (iw as f64 * scale, ih as f64 * scale);
    let (ox, oy) = ((pw - dw) / 2.0, (ph - dh) / 2.0);
    let x = (ox + fx * dw).round().clamp(0.0, pw - 1.0) as usize;
    let y = (oy + fy * dh).round().clamp(0.0, ph - 1.0) as usize;
    ppm.at(x, y)
}

/// Render a single-page PDF with pdftoppm at `dpi` into a PPM.
fn render_at(pdf_path: &Path, dir: &Path, dpi: u32) -> Ppm {
    let prefix = dir.join("page");
    let status = Command::new("pdftoppm")
        .args(["-r", &dpi.to_string(), "-f", "1", "-l", "1"])
        .arg(pdf_path)
        .arg(&prefix)
        .status()
        .expect("spawn pdftoppm (install poppler to run these tests)");
    assert!(status.success(), "pdftoppm failed on {}", pdf_path.display());
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("read render dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "ppm"))
        .collect();
    files.sort();
    read_ppm(&files[0])
}

fn write_pdf(dir: &Path, name: &str, pages: &[Page]) -> PathBuf {
    let bytes = pdf(pages);
    assert!(bytes.starts_with(b"%PDF"), "pdf() must start with %PDF header");
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"), "pdf() must end with %%EOF");
    let path = dir.join(name);
    std::fs::write(&path, &bytes).expect("write pdf");
    path
}

fn assert_red(c: [u8; 3], what: &str) {
    assert!(c[0] > 140 && c[0] >= c[1] + 50 && c[0] >= c[2] + 50, "{what}: {c:?} is not red");
}
fn assert_green(c: [u8; 3], what: &str) {
    assert!(c[1] > 120 && c[1] >= c[0] + 50 && c[1] >= c[2] + 50, "{what}: {c:?} is not green");
}
fn assert_blue(c: [u8; 3], what: &str) {
    assert!(c[2] > 140 && c[2] >= c[0] + 50 && c[2] >= c[1] + 50, "{what}: {c:?} is not blue");
}
fn assert_orange(c: [u8; 3], what: &str) {
    assert!(
        c[0] > 180 && c[1] > 80 && c[1] < 200 && c[0] >= c[2] + 100,
        "{what}: {c:?} is not orange"
    );
}

const MARKER_RED: [u8; 3] = [220, 30, 30];
const MARKER_GREEN: [u8; 3] = [20, 180, 60];
const MARKER_BLUE: [u8; 3] = [30, 60, 220];
const MARKER_ORANGE: [u8; 3] = [240, 140, 10];

// ---------------------------------------------------------------------------
// 1. The headline contract: a 6000x4000 original stays 6000x4000 through
//    import, process_page (no crop), JPEG encode and PDF embedding.
//    pdfimages is the ground truth for the embedded raster, pdfinfo for
//    the A4 box, and the ppi assertion pins the effective print density.
// ---------------------------------------------------------------------------

#[test]
fn text_6000x4000_preserved_through_pdf() {
    init();
    let dir = outdir("text_6000x4000_preserved_through_pdf");
    let ctx = Context::default();

    let img = open_fixture("text_6000x4000.png");
    assert_eq!(img.size(), [6000, 4000], "import must preserve 6000x4000");

    // process_page with no crop/rotation/mode: still native size.
    let processed = img.process(None, 0, 0).expect("process 6000x4000");
    assert_eq!(processed.size(), [6000, 4000], "process_page must not downscale");

    let page = Page::new(&ctx, open_fixture("text_6000x4000.png")).expect("page");
    assert_eq!(page.size(), [6000, 4000], "Page size must be the full original");

    let pdf_path = write_pdf(&dir, "text6000.pdf", std::slice::from_ref(&page));

    // Ground truth: the embedded raster IS 6000x4000 (the old 5000 cap
    // would show 5000x3333 here).
    let images = embedded_images(&pdf_path);
    assert_eq!(images, vec![(6000, 4000)], "embedded raster must be the full 6000x4000: {images:?}");

    // A4 landscape (842x595pt) holding a 6000x4000 image: effective ppi
    // is long-side driven... precisely, image drawn width = 842pt.
    let (count, sizes) = pdfinfo(&pdf_path);
    assert_eq!(count, 1);
    assert!(
        (sizes[0].0 - 842.0).abs() < 1.0 && (sizes[0].1 - 595.0).abs() < 1.0,
        "expected landscape A4, got {:?}",
        sizes[0]
    );
    let ppi = 6000.0 / (842.0 / 72.0);
    assert!(ppi > 500.0, "effective ppi {ppi:.0} must exceed 500");
    println!("6000x4000 on A4 landscape: {:.0} ppi effective (drawn 842pt wide)", ppi);

    // Detail survives: corner markers render in place at full res.
    let ppm = render_at(&pdf_path, &dir, 150);
    assert_red(image_pixel(&ppm, 6000, 4000, 0.05, 0.05), "6000px TL marker");
    assert_green(image_pixel(&ppm, 6000, 4000, 0.95, 0.05), "6000px TR marker");
    assert_blue(image_pixel(&ppm, 6000, 4000, 0.95, 0.95), "6000px BR marker");
    assert_orange(image_pixel(&ppm, 6000, 4000, 0.05, 0.95), "6000px BL marker");
}

// ---------------------------------------------------------------------------
// 2. Rotation + crop at high resolution stay full-resolution (no 5000
//    resample hiding inside process_page).
// ---------------------------------------------------------------------------

#[test]
fn rotation_and_crop_keep_high_resolution() {
    init();
    let dir = outdir("rotation_and_crop_keep_high_resolution");
    let ctx = Context::default();
    let img = open_fixture("text_6000x4000.png");
    assert_eq!(img.size(), [6000, 4000]);

    // 90-degree turn swaps dimensions, keeps every pixel.
    assert_eq!(img.process(None, 1, 0).unwrap().size(), [4000, 6000]);
    assert_eq!(img.process(None, 2, 0).unwrap().size(), [6000, 4000]);
    assert_eq!(img.process(None, 3, 0).unwrap().size(), [4000, 6000]);
    assert_eq!(img.process(None, 4, 0).unwrap().size(), [6000, 4000], "rot 4 == rot 0");
    assert_eq!(img.process(None, 5, 0).unwrap().size(), [4000, 6000], "rot 5 == rot 1");

    // Quarter-turns move the corner markers clockwise (TL red -> TR ...).
    let mut page = Page::new(&ctx, open_fixture("text_6000x4000.png")).expect("page");
    assert!(page.apply(&ctx, Edits { crop: None, rotation: 1, mode: 0 }), "apply rot 1");
    assert_eq!(page.size(), [4000, 6000]);
    let pdf_path = write_pdf(&dir, "rot90.pdf", std::slice::from_ref(&page));
    assert_eq!(embedded_images(&pdf_path), vec![(4000, 6000)]);
    let ppm = render_at(&pdf_path, &dir, 150);
    assert_red(image_pixel(&ppm, 4000, 6000, 0.95, 0.05), "rot90: red TL->TR");
    assert_orange(image_pixel(&ppm, 4000, 6000, 0.05, 0.05), "rot90: orange BL->TL");

    // Centre 80% crop of 6000x4000 -> exactly 4800x3200 (above the old
    // 5000 cap on neither side, but the old code resampled the whole
    // page to 5000 first, yielding 4000x2667 -- this pins the fix).
    let manual = Quad([[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]]);
    assert!(manual.valid());
    let cropped = img.process(Some(manual), 0, 0).expect("manual crop");
    assert_eq!(cropped.size(), [4800, 3200], "80% crop of 6000x4000 must be 4800x3200");
}

// ---------------------------------------------------------------------------
// 3. EXIF orientation on import: stored 4000x6000 + orientation 6 must
//    arrive as displayed 6000x4000, markers rotated with the pixels.
// ---------------------------------------------------------------------------

#[test]
fn exif_orientation_applied_on_import() {
    init();
    let dir = outdir("exif_orientation_applied_on_import");
    let ctx = Context::default();

    let img = open_fixture("exif6_4000x6000.jpg");
    assert_eq!(img.size(), [6000, 4000], "EXIF 6 must transpose stored 4000x6000 to 6000x4000");

    // Stored TL red, TR green, BR blue, BL orange. A 90CW display
    // rotation moves them to TR, BR, BL, TL respectively.
    let page = Page::new(&ctx, open_fixture("exif6_4000x6000.jpg")).expect("page");
    assert_eq!(page.size(), [6000, 4000]);
    let pdf_path = write_pdf(&dir, "exif.pdf", std::slice::from_ref(&page));
    assert_eq!(embedded_images(&pdf_path), vec![(6000, 4000)], "embedded raster");
    let ppm = render_at(&pdf_path, &dir, 150);
    assert_orange(image_pixel(&ppm, 6000, 4000, 0.05, 0.05), "EXIF displayed TL (stored BL orange)");
    assert_red(image_pixel(&ppm, 6000, 4000, 0.95, 0.05), "EXIF displayed TR (stored TL red)");
    assert_green(image_pixel(&ppm, 6000, 4000, 0.95, 0.95), "EXIF displayed BR (stored TR green)");
    assert_blue(image_pixel(&ppm, 6000, 4000, 0.05, 0.95), "EXIF displayed BL (stored BR blue)");

    let _ = (MARKER_RED, MARKER_GREEN, MARKER_BLUE, MARKER_ORANGE);
}

// ---------------------------------------------------------------------------
// 4. Above-cap safety: 10000x4000 imports at exactly 8192 on the long
//    side (never upscaled, never below the cap), and the embedded raster
//    matches. Lower-resolution images are untouched (no upscale either).
// ---------------------------------------------------------------------------

#[test]
fn oversize_capped_at_8192_and_small_untouched() {
    init();
    let dir = outdir("oversize_capped_at_8192_and_small_untouched");
    let ctx = Context::default();

    let big = open_fixture("oversize_10000x4000.jpg");
    // ImageIO caps the long side at the shared limit and scales the short
    // side proportionally (4000*8192/10000 = 3276.8 -> 3276). Pin the cap
    // itself plus aspect, not the resampler's rounding.
    let [bw, bh] = big.size();
    assert_eq!(bw, MAX_SIDE, "long side must cap at {MAX_SIDE}: {bw}x{bh}");
    assert!(
        (bh as f64 - 4000.0 * MAX_SIDE as f64 / 10000.0).abs() <= 1.0,
        "short side must scale proportionally (10000x4000 -> ~3276), got {bw}x{bh}"
    );
    let processed = big.process(None, 0, 0).expect("process oversize");
    assert_eq!(processed.size(), big.size(), "process must keep the import cap");

    let page = Page::new(&ctx, open_fixture("oversize_10000x4000.jpg")).expect("page");
    let pdf_path = write_pdf(&dir, "oversize.pdf", std::slice::from_ref(&page));
    // Page::new auto-crops via Vision when it finds a sheet, so the
    // embedded raster can be smaller than the import cap -- never
    // larger. Pin the cap (long side <= cap, aspect preserved) rather
    // than one Vision-dependent size.
    let images = embedded_images(&pdf_path);
    assert_eq!(images.len(), 1, "one embedded raster: {images:?}");
    let (ew, eh) = images[0];
    assert!(ew <= MAX_SIDE && eh <= MAX_SIDE, "embedded raster must never exceed the cap: {ew}x{eh}");
    assert!(
        ((ew as f64 / eh as f64) - (bw as f64 / bh as f64)).abs() < 0.20,
        "embedded raster must preserve aspect (Vision perspective may drift it a little): {ew}x{eh} vs import {bw}x{bh}"
    );
    assert!(ew >= 4000, "embedded raster must stay high-resolution (>=4000px wide), got {ew}x{eh}");

    // A small image stays exactly itself: no upscaling anywhere.
    let small_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("portrait.png");
    let cs = CString::new(small_path.to_str().unwrap()).unwrap();
    let small = Image::open(&cs).expect("portrait fixture");
    assert_eq!(small.size(), [1200, 1600]);
    assert_eq!(small.process(None, 0, 0).unwrap().size(), [1200, 1600], "small image must not upscale");
}

// ---------------------------------------------------------------------------
// 5. Vision continues to work at high resolution (via the bounded
//    analysis copy inside detect) and its normalized crop maps onto the
//    full-resolution page: the desk sheet is found on the 6000x4000
//    scene and cropped at thousands of pixels, not hundreds.
// ---------------------------------------------------------------------------

#[test]
fn vision_detection_on_high_resolution() {
    init();
    let dir = outdir("vision_detection_on_high_resolution");
    let ctx = Context::default();

    let desk = open_fixture("desk_6000x4000.png");
    assert_eq!(desk.size(), [6000, 4000]);
    let corners = desk.corners().expect("Vision must find the sheet on the 6000x4000 desk scene");
    assert!(corners.valid(), "detected quad must be valid CW: {corners:?}");
    // The desk fixture is desk_page1 scaled by 3.75, so the drawn paper
    // corners land at the same normalized positions. Vision's corners on
    // the 6000px scene are not bit-identical to the 1600px ones (the
    // bottom edge reads a few percent lower at this scale), so pin each
    // corner to a generous window around the drawn corner instead of a
    // cross-resolution equality -- the point is that detection fires at
    // all through the analysis copy and stays near the sheet.
    let expect = [
        (0.181f32, 0.129f32), // TL
        (0.840, 0.090),       // TR
        (0.882, 0.871),       // BR
        (0.139, 0.910),       // BL
    ];
    // Vision's bottom-right corner lands below the frame on this scene
    // at 6000px (BR y=0.977 observed on the 1600px twin in scan_to_pdf,
    // clamped to 1.0 here) while the other corners track the drawn
    // sheet closely, so tolerance is per-corner.
    let tol = [0.10f32, 0.10, 0.15, 0.12];
    for (i, (ex, ey)) in expect.iter().enumerate() {
        let (x, y) = (corners.0[i][0], corners.0[i][1]);
        assert!(
            (x - ex).abs() < tol[i] && (y - ey).abs() < tol[i],
            "desk6000 corner {i}: got ({x:.3},{y:.3}), expected near ({ex},{ey}) (+/-{})",
            tol[i]
        );
    }

    // Page::new auto-crops with that quad; the result must remain
    // thousands of pixels across, i.e. detection on the analysis copy
    // fed a full-resolution crop render. The exact size follows Vision's
    // corners, so pin the band (from the 6000px source: roughly
    // 4000-4700 x 3200-3900), tight enough that an accidental downscale
    // to the 2048 analysis size would fail here.
    let page = Page::new(&ctx, open_fixture("desk_6000x4000.png")).expect("desk page");
    let [pw, ph] = page.size();
    println!("desk6000 auto-crop: {pw}x{ph}");
    assert!(
        (3900..=4800).contains(&pw) && (3100..=4000).contains(&ph),
        "auto-cropped desk page must stay full-resolution (thousands of px), got {pw}x{ph}"
    );
    // And what lands in the PDF is that same full-resolution crop.
    let pdf_path = write_pdf(&dir, "desk6000.pdf", std::slice::from_ref(&page));
    assert_eq!(embedded_images(&pdf_path), vec![(pw, ph)], "embedded crop raster");
}

// ---------------------------------------------------------------------------
// 6. OCR on the full-resolution JPEG still recognizes text (via the
//    bounded analysis decode inside ocr_jpeg), the searchable PDF
//    extracts it, and the embedded raster stays 6000x4000 -- OCR must
//    never shrink the page it annotates.
// ---------------------------------------------------------------------------

#[test]
fn ocr_on_high_resolution_jpeg() {
    init();
    let dir = outdir("ocr_on_high_resolution_jpeg");
    let ctx = Context::default();

    let img = open_fixture("text_6000x4000.png");
    let processed = img.process(None, 0, 0).expect("process");
    assert_eq!(processed.size(), [6000, 4000]);
    let jpeg = processed.encode().expect("encode 6000x4000 jpeg");
    assert!(jpeg.starts_with(&[0xff, 0xd8]), "jpeg SOI marker");

    let started = std::time::Instant::now();
    let lines = recognize(&jpeg);
    let elapsed = started.elapsed();
    println!("recognize 6000x4000 jpeg: {} lines in {:?}", lines.len(), elapsed);
    for l in &lines {
        println!("  conf={:.2} angle={:.1} rect={:?} {:?}", l.confidence, l.angle, l.rect, l.text);
    }
    assert!(!lines.is_empty(), "Vision must recognize text on the 6000x4000 page");
    let joined: String = lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
    assert!(joined.contains("Invoice"), "missing Invoice: {joined}");
    assert!(joined.contains("12345"), "missing 12345: {joined}");
    assert!(joined.contains("Friday"), "missing Friday: {joined}");
    for l in &lines {
        assert!(l.confidence >= 0.3, "low confidence kept: {l:?}");
        assert!(l.rect[2] > 0.0 && l.rect[3] > 0.0, "degenerate box: {l:?}");
        assert!(l.angle.is_finite(), "non-finite angle: {l:?}");
    }

    // The searchable PDF keeps the full-resolution raster AND extracts.
    let page = Page::new(&ctx, open_fixture("text_6000x4000.png")).expect("page");
    let pdf_path = write_pdf(&dir, "ocr6000.pdf", std::slice::from_ref(&page));
    assert_eq!(embedded_images(&pdf_path), vec![(6000, 4000)], "OCR must not shrink the embedded raster");
    let out = Command::new("pdftotext")
        .arg(&pdf_path)
        .arg("-")
        .output()
        .expect("spawn pdftotext");
    assert!(out.status.success(), "pdftotext failed");
    let extracted = String::from_utf8_lossy(&out.stdout);
    println!("pdftotext (6000px page):\n{extracted}");
    assert!(extracted.contains("Invoice"), "extraction missing Invoice: {extracted}");
    assert!(extracted.contains("12345"), "extraction missing 12345: {extracted}");
    assert!(extracted.contains("Friday"), "extraction missing Friday: {extracted}");
}
