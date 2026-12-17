//! Repeatable synthetic scan-to-PDF integration tests.
//!
//! Everything here runs on generated fixtures only (tests/fixtures/, see
//! generate_fixtures.py) -- no camera, no private data, no physical paper.
//! The pipeline under test is the desktop app's: native image load
//! (ImageIO/CoreImage), Vision document detection, manual perspective crop,
//! rotation, grayscale/enhance modes, and multipage PDF export
//! (pdf-writer). Exported PDFs are verified externally with Poppler:
//! `pdfinfo` for page count/size and `pdftoppm` renders (PPM) sampled for
//! page order, orientation and colour.
//!
//! Run: cargo test --release --locked --test scan_to_pdf
//! The multipage test leaves its synthetic PDF at
//! target/test-output/multipage-scan.pdf for manual CTO review.

#[path = "../src/document.rs"]
mod document;
#[path = "../src/native.rs"]
mod native;

use document::{pdf, Edits, Page, Quad};
use eframe::egui::Context;
use native::Image;
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;

// native.rs needs Quad at the crate root (crate::Quad), mirroring main.rs.
#[allow(unused_imports)]
use document::Quad as _RootQuad;

static INIT: Once = Once::new();

/// One-time CIContext/Vision warm-up. discover() creates the shared
/// CIContext that read_image/detect/process_page all rely on; without it
/// the native calls have no context to render or detect with.
fn init() {
    INIT.call_once(|| {
        let _ = native::cameras();
    });
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn open_fixture(name: &str) -> Image {
    init();
    let path = fixture(name);
    let cs = CString::new(path.to_str().expect("fixture path is utf-8")).expect("no nul");
    Image::open(&cs).unwrap_or_else(|| panic!("fixture {name} should open"))
}

fn open_path(path: &Path) -> Option<Image> {
    init();
    let cs = CString::new(path.to_str().expect("path is utf-8")).ok()?;
    Image::open(&cs)
}

fn outdir(test: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("test-output")
        .join(test);
    std::fs::create_dir_all(&dir).expect("create outdir");
    dir
}

// ---------------------------------------------------------------------------
// Poppler oracle helpers
// ---------------------------------------------------------------------------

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
        // skip whitespace and #-comments between tokens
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
    let max: usize = tokens[3].parse().expect("ppm maxval");
    assert_eq!(max, 255, "expected 8-bit PPM");
    // exactly one whitespace byte separates the header from the raster
    i += 1;
    let need = w * h * 3;
    assert!(
        data.len() - i >= need,
        "PPM raster truncated: {} < {need}",
        data.len() - i
    );
    Ppm {
        w,
        h,
        px: data[i..i + need].to_vec(),
    }
}

/// Sample the rendered page at image-relative coordinates, mirroring the
/// centred letterbox fit document::pdf performs (image fitted inside the
/// A4 page, aspect preserved). fx/fy are fractions across the source image.
fn image_pixel(ppm: &Ppm, iw: usize, ih: usize, fx: f64, fy: f64) -> [u8; 3] {
    let (pw, ph) = (ppm.w as f64, ppm.h as f64);
    let scale = (pw / iw as f64).min(ph / ih as f64);
    let (dw, dh) = (iw as f64 * scale, ih as f64 * scale);
    let (ox, oy) = ((pw - dw) / 2.0, (ph - dh) / 2.0);
    let x = (ox + fx * dw).round().clamp(0.0, pw - 1.0) as usize;
    let y = (oy + fy * dh).round().clamp(0.0, ph - 1.0) as usize;
    ppm.at(x, y)
}

/// Run pdfinfo and return (page count, per-page (w,h) in points).
/// pdfinfo only prints per-page sizes with -f/-l, so this runs twice:
/// once for the page count, once for the size of every page.
fn pdfinfo(pdf: &Path) -> (usize, Vec<(f64, f64)>) {
    let run = |args: &[&str]| -> String {
        let out = Command::new("pdfinfo")
            .args(args)
            .arg(pdf)
            .output()
            .expect("spawn pdfinfo (install poppler to run these tests)");
        assert!(
            out.status.success(),
            "pdfinfo failed on {}: {}",
            pdf.display(),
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
            let nums: Vec<f64> = after
                .split_whitespace()
                .filter_map(|t| t.parse::<f64>().ok())
                .collect();
            if nums.len() >= 2 {
                sizes.push((nums[0], nums[1]));
            }
        }
    }
    (pages, sizes)
}

/// Render a PDF with pdftoppm at 72dpi (1pt = 1px) into PPM pages, in order.
fn render(pdf: &Path, dir: &Path) -> Vec<Ppm> {
    let prefix = dir.join("page");
    let status = Command::new("pdftoppm")
        .args(["-r", "72"])
        .arg(pdf)
        .arg(&prefix)
        .status()
        .expect("spawn pdftoppm (install poppler to run these tests)");
    assert!(status.success(), "pdftoppm failed on {}", pdf.display());
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("read render dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "ppm"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "pdftoppm produced no pages");
    files.iter().map(|f| read_ppm(f)).collect()
}

fn write_pdf(dir: &Path, name: &str, pages: &[Page]) -> PathBuf {
    let bytes = pdf(pages);
    assert!(bytes.starts_with(b"%PDF"), "pdf() must start with %PDF header");
    assert!(
        bytes.windows(5).any(|w| w == b"%%EOF"),
        "pdf() must end with %%EOF"
    );
    let path = dir.join(name);
    std::fs::write(&path, &bytes).expect("write pdf");
    path
}

// ---------------------------------------------------------------------------
// Colour assertions (JPEG q92 + Poppler render tolerances)
// ---------------------------------------------------------------------------

fn assert_near(c: [u8; 3], expected: [u8; 3], tol: i32, what: &str) {
    for ch in 0..3 {
        let d = (c[ch] as i32 - expected[ch] as i32).abs();
        assert!(
            d <= tol,
            "{what}: channel {ch} = {} (pixel {c:?}), expected {:?} +/-{tol}",
            c[ch],
            expected,
        );
    }
}

fn assert_gray(c: [u8; 3], tol: u8, what: &str) {
    let spread = c.iter().max().unwrap() - c.iter().min().unwrap();
    assert!(spread <= tol, "{what}: {c:?} spread {spread} > {tol} (not gray)");
}

/// Channel dominance: strong hue marker (fixtures use saturated colours).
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

/// The four saturated corner markers of portrait.png / the desk sheet:
/// TL red, TR green, BR blue, BL orange.
const MARKER_RED: [u8; 3] = [220, 30, 30];
const MARKER_GREEN: [u8; 3] = [20, 180, 60];
const MARKER_BLUE: [u8; 3] = [30, 60, 220];
const MARKER_ORANGE: [u8; 3] = [240, 140, 10];
const PAPER: [u8; 3] = [250, 250, 248];

fn target_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target")
}

// ---------------------------------------------------------------------------
// 1. Native image load
// ---------------------------------------------------------------------------

#[test]
fn native_image_load() {
    init();
    assert_eq!(open_fixture("desk_page1.png").size(), [1600, 1200]);
    assert_eq!(open_fixture("portrait.png").size(), [1200, 1600]);
    assert_eq!(open_fixture("landscape.png").size(), [1600, 1200]);

    // Missing file, empty path, directory and non-image bytes must fail
    // cleanly (None), never panic or yield a bogus image.
    let missing = target_dir().join("test-output/no-such-file.png");
    assert!(open_path(&missing).is_none(), "missing file must not open");

    let empty = CString::new("").unwrap();
    assert!(Image::open(&empty).is_none(), "empty path must not open");

    let dir = fixture("desk_page1.png").parent().unwrap().to_path_buf();
    assert!(open_path(&dir).is_none(), "directory must not open as image");

    let dir_out = outdir("native_image_load");
    let garbage = dir_out.join("garbage.png");
    std::fs::write(&garbage, b"this is not an image at all").unwrap();
    assert!(open_path(&garbage).is_none(), "garbage bytes must not open");
}

// ---------------------------------------------------------------------------
// 2. Quad validity (pure geometry, mirrors the crop-drag guard in main.rs)
// ---------------------------------------------------------------------------

#[test]
fn quad_validity() {
    // Full frame and an inset clockwise quad are valid.
    assert!(Quad::default().valid(), "default full-frame quad");
    let inset = Quad([[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]]);
    assert!(inset.valid(), "inset CW quad");

    // Counter-clockwise winding is rejected (native/detect contract is CW).
    let ccw = Quad([[0.1, 0.1], [0.1, 0.9], [0.9, 0.9], [0.9, 0.1]]);
    assert!(!ccw.valid(), "CCW quad");

    // Tiny crops are rejected (below the 0.005 turn threshold).
    let tiny = Quad([[0.4, 0.4], [0.41, 0.4], [0.41, 0.41], [0.4, 0.41]]);
    assert!(!tiny.valid(), "tiny quad");

    // Folded/bow-tie quads are rejected.
    let folded = Quad([[0.9, 0.9], [0.1, 0.1], [0.9, 0.1], [0.1, 0.9]]);
    assert!(!folded.valid(), "folded quad");

    // Out-of-normalised-range coordinates are rejected.
    let negative = Quad([[-0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]]);
    assert!(!negative.valid(), "negative coordinate");
    let over = Quad([[0.1, 0.1], [1.1, 0.1], [0.9, 0.9], [0.1, 0.9]]);
    assert!(!over.valid(), "coordinate > 1");

    // NaN and degenerate repeated points are rejected.
    let nan = Quad([[0.1, 0.1], [f32::NAN, 0.1], [0.9, 0.9], [0.1, 0.9]]);
    assert!(!nan.valid(), "NaN coordinate");
    let degenerate = Quad([[0.1, 0.1], [0.1, 0.1], [0.9, 0.9], [0.1, 0.9]]);
    assert!(!degenerate.valid(), "repeated corner");
}

// ---------------------------------------------------------------------------
// 3. Vision document detection
// ---------------------------------------------------------------------------

#[test]
fn vision_detection() {
    init();

    // The desk fixture must detect its perspective sheet, roughly at the
    // drawn paper corners (280,150)(1340,105)(1400,1040)(210,1095)/1600x1200.
    let desk = open_fixture("desk_page1.png");
    let corners = desk.corners().expect("Vision must find the desk sheet");
    assert!(corners.valid(), "detected quad must be valid CW: {corners:?}");
    let expect = [
        (0.181f32, 0.129f32), // TL
        (0.840, 0.090),       // TR
        (0.882, 0.871),       // BR
        (0.139, 0.910),       // BL
    ];
    for (i, (ex, ey)) in expect.iter().enumerate() {
        let (x, y) = (corners.0[i][0], corners.0[i][1]);
        assert!(
            (x - ex).abs() < 0.07 && (y - ey).abs() < 0.07,
            "corner {i}: got ({x:.3},{y:.3}), expected near ({ex},{ey})"
        );
    }

    // A blank full-frame page has no document boundary to segment.
    let portrait = open_fixture("portrait.png");
    assert!(
        portrait.corners().is_none(),
        "blank portrait page must not produce a detection"
    );

    // If Vision segments the saturated landscape sheet at all, the quad
    // must still satisfy the crop contract.
    let landscape = open_fixture("landscape.png");
    if let Some(q) = landscape.corners() {
        assert!(q.valid(), "landscape detection must be a valid quad: {q:?}");
    }

    // The detected desk crop, rendered, must show paper (not desk) with
    // the corner markers in the right places.
    let dir = outdir("vision_detection");
    let ctx = Context::default();
    let mut page = Page::new(&ctx, open_fixture("desk_page1.png")).expect("desk page");
    let [pw, ph] = page.size();
    assert!(
        (1000..=1400).contains(&pw) && (900..=1200).contains(&ph),
        "vision-cropped desk page size {pw}x{ph}, expected ~1190x1059"
    );
    let pdf_path = write_pdf(&dir, "desk.pdf", std::slice::from_ref(&page));
    let pages = render(&pdf_path, &dir);
    let ppm = &pages[0];
    let center = image_pixel(ppm, pw, ph, 0.5, 0.5);
    assert_near(center, PAPER, 20, "desk crop centre must be paper");
    // Markers sit just inside the paper corners; sample there.
    assert_red(image_pixel(ppm, pw, ph, 0.05, 0.06), "desk TL marker");
    assert_green(image_pixel(ppm, pw, ph, 0.95, 0.06), "desk TR marker");
    assert_blue(image_pixel(ppm, pw, ph, 0.95, 0.94), "desk BR marker");
    assert_orange(image_pixel(ppm, pw, ph, 0.05, 0.94), "desk BL marker");
    let _ = &mut page;
}

// ---------------------------------------------------------------------------
// 4. Manual perspective crop
// ---------------------------------------------------------------------------

#[test]
fn manual_perspective_crop() {
    init();
    let dir = outdir("manual_perspective_crop");
    let ctx = Context::default();
    let img = open_fixture("landscape.png");

    // Centre 80% of the 1600x1200 landscape page -> exactly 1280x960.
    let manual = Quad([[0.1, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]]);
    assert!(manual.valid());
    let cropped = img.process(Some(manual), 0, 0).expect("manual crop");
    assert_eq!(cropped.size(), [1280, 960]);

    // Through Page::apply the same crop must round-trip into the PDF:
    // centre is the blue block, upper-left remnant is red, lower-right blue.
    let mut page = Page::new(&ctx, open_fixture("landscape.png")).expect("landscape page");
    assert!(
        page.apply(&ctx, Edits {
            crop: Some(manual),
            rotation: 0,
            mode: 0
        }),
        "apply manual crop"
    );
    assert_eq!(page.size(), [1280, 960]);
    let pdf_path = write_pdf(&dir, "manual.pdf", std::slice::from_ref(&page));
    let pages = render(&pdf_path, &dir);
    let ppm = &pages[0];
    let (iw, ih) = (1280usize, 960usize);
    assert_blue(image_pixel(ppm, iw, ih, 0.5, 0.5), "manual crop centre (blue block)");
    assert_red(image_pixel(ppm, iw, ih, 0.08, 0.10), "manual crop TL remnant (red block)");
    assert_blue(image_pixel(ppm, iw, ih, 0.92, 0.90), "manual crop BR remnant (blue block)");

    // A desk-style manual quad (approximating the paper) crops to a
    // paper-dominated page: centre must be paper-white, not desk brown.
    let desk = open_fixture("desk_page1.png");
    let desk_quad = Quad([[0.175, 0.125], [0.84, 0.09], [0.88, 0.87], [0.14, 0.91]]);
    assert!(desk_quad.valid(), "desk approx quad");
    let desk_page = Page::new(&ctx, desk).expect("desk page");
    // Page::new already auto-crops via Vision; apply the manual quad on top.
    let mut desk_page = desk_page;
    assert!(
        desk_page.apply(
            &ctx,
            Edits {
                crop: Some(desk_quad),
                rotation: 0,
                mode: 0
            }
        ),
        "apply desk manual crop"
    );
    let [dw, dh] = desk_page.size();
    let pdf_path2 = write_pdf(&dir, "desk-manual.pdf", std::slice::from_ref(&desk_page));
    let pages2 = render(&pdf_path2, &dir);
    let ppm2 = &pages2[0];
    assert_near(
        image_pixel(ppm2, dw, dh, 0.5, 0.5),
        PAPER,
        20,
        "manual desk crop centre must be paper",
    );
}

// ---------------------------------------------------------------------------
// 5. Rotation (90-degree steps, clockwise)
// ---------------------------------------------------------------------------

#[test]
fn rotation_orients_corners() {
    init();
    let dir = outdir("rotation_orients_corners");
    let ctx = Context::default();
    let img = open_fixture("portrait.png");

    // Dimensions swap on odd quarter-turns; rotation wraps mod 4 natively.
    assert_eq!(img.process(None, 0, 0).unwrap().size(), [1200, 1600]);
    assert_eq!(img.process(None, 1, 0).unwrap().size(), [1600, 1200]);
    assert_eq!(img.process(None, 2, 0).unwrap().size(), [1200, 1600]);
    assert_eq!(img.process(None, 3, 0).unwrap().size(), [1600, 1200]);
    assert_eq!(img.process(None, 4, 0).unwrap().size(), [1200, 1600], "rot 4 == rot 0");
    assert_eq!(img.process(None, 5, 0).unwrap().size(), [1600, 1200], "rot 5 == rot 1");

    // Corner markers cycle clockwise: TL red -> TR green -> BR blue -> BL orange.
    // Each entry: (TL, TR, BR, BL) markers expected after the rotation.
    let expected: [[(u8, &str); 4]; 4] = [
        [(0, "red"), (1, "green"), (2, "blue"), (3, "orange")], // 0:   R G B O
        [(3, "orange"), (0, "red"), (1, "green"), (2, "blue")], // 90CW
        [(2, "blue"), (3, "orange"), (0, "red"), (1, "green")], // 180
        [(1, "green"), (2, "blue"), (3, "orange"), (0, "red")], // 270CW
    ];
    let checks: [fn([u8; 3], &str); 4] = [assert_red, assert_green, assert_blue, assert_orange];
    let points = [(0.07f64, 0.07f64), (0.93, 0.07), (0.93, 0.93), (0.07, 0.93)];

    for r in 0..4u8 {
        let mut page = Page::new(&ctx, open_fixture("portrait.png")).expect("portrait page");
        assert!(
            page.apply(
                &ctx,
                Edits {
                    crop: None,
                    rotation: r,
                    mode: 0
                }
            ),
            "apply rotation {r}"
        );
        let [iw, ih] = page.size();
        let sub = dir.join(format!("rot{r}"));
        std::fs::create_dir_all(&sub).unwrap();
        let pdf_path = write_pdf(&sub, "rot.pdf", std::slice::from_ref(&page));
        let pages = render(&pdf_path, &sub);
        let ppm = &pages[0];
        for (corner, &(marker, name)) in points.iter().zip(expected[r as usize].iter()) {
            let c = image_pixel(ppm, iw, ih, corner.0, corner.1);
            checks[marker as usize](c, &format!("rot{r} corner {name}"));
        }
        // Even turns keep portrait page geometry, odd turns go landscape.
        let (count, sizes) = pdfinfo(&pdf_path);
        assert_eq!(count, 1);
        if r % 2 == 0 {
            assert!(
                (sizes[0].0 - 595.0).abs() < 1.0 && (sizes[0].1 - 842.0).abs() < 1.0,
                "rot{r} must be portrait A4, got {:?}",
                sizes[0]
            );
        } else {
            assert!(
                (sizes[0].0 - 842.0).abs() < 1.0 && (sizes[0].1 - 595.0).abs() < 1.0,
                "rot{r} must be landscape A4, got {:?}",
                sizes[0]
            );
        }
        let _ = (iw, ih);
    }
}

// ---------------------------------------------------------------------------
// 6. Grayscale / enhance modes
// ---------------------------------------------------------------------------

#[test]
fn grayscale_and_enhance_modes() {
    init();
    let dir = outdir("grayscale_and_enhance_modes");
    let ctx = Context::default();

    // Mode 2 (B&W): every sampled saturated colour must render neutral.
    let mut page = Page::new(&ctx, open_fixture("portrait.png")).expect("portrait page");
    assert!(
        page.apply(
            &ctx,
            Edits {
                crop: None,
                rotation: 0,
                mode: 2
            }
        ),
        "apply grayscale"
    );
    let [iw, ih] = page.size();
    let pdf_path = write_pdf(&dir, "gray.pdf", std::slice::from_ref(&page));
    let pages = render(&pdf_path, &dir);
    let ppm = &pages[0];
    for (label, (fx, fy)) in [
        ("TL red marker", (0.07f64, 0.07f64)),
        ("TR green marker", (0.93, 0.07)),
        ("BR blue marker", (0.93, 0.93)),
        ("BL orange marker", (0.07, 0.93)),
        ("magenta block", (0.5, 0.44)),
    ] {
        assert_gray(image_pixel(ppm, iw, ih, fx, fy), 8, &format!("grayscale {label}"));
    }

    // Mode 0 (original) and mode 1 (enhanced) must both keep strong colour.
    for mode in [0u8, 1] {
        let mut page = Page::new(&ctx, open_fixture("portrait.png")).expect("portrait page");
        assert!(
            page.apply(
                &ctx,
                Edits {
                    crop: None,
                    rotation: 0,
                    mode,
                }
            ),
            "apply mode {mode}"
        );
        let sub = dir.join(format!("mode{mode}"));
        std::fs::create_dir_all(&sub).unwrap();
        let pdf_path = write_pdf(&sub, "mode.pdf", std::slice::from_ref(&page));
        let pages = render(&pdf_path, &sub);
        let ppm = &pages[0];
        let c = image_pixel(ppm, iw, ih, 0.07, 0.07);
        assert_red(c, &format!("mode {mode} TL must stay red"));
        let spread = c.iter().max().unwrap() - c.iter().min().unwrap();
        assert!(spread > 80, "mode {mode} TL spread {spread} too low (colour lost?)");
    }
}

// ---------------------------------------------------------------------------
// 7. Page apply round-trip + embedded JPEG sanity
// ---------------------------------------------------------------------------

#[test]
fn page_apply_roundtrip_and_jpeg() {
    init();
    let ctx = Context::default();
    let mut page = Page::new(&ctx, open_fixture("portrait.png")).expect("portrait page");

    // Embedded JPEG must be a well-formed stream (SOI..EOI).
    assert!(page.jpeg().len() > 1000, "jpeg suspiciously small");
    assert!(page.jpeg().starts_with(&[0xff, 0xd8]), "jpeg SOI marker");
    assert!(page.jpeg().ends_with(&[0xff, 0xd9]), "jpeg EOI marker");
    assert_eq!(page.size(), [1200, 1600]);

    // Rotate 90 keeps working and changes geometry; rotating the full
    // turn (4 steps) restores the original geometry.
    for _ in 0..4 {
        assert!(
            page.apply(
                &ctx,
                Edits {
                    crop: None,
                    rotation: (page.edits.rotation + 1) % 4,
                    mode: 0
                }
            ),
            "apply rotation step"
        );
    }
    assert_eq!(page.edits.rotation, 0);
    assert_eq!(page.size(), [1200, 1600], "full turn restores size");

    // Unknown mode values pass through the native filter without crashing
    // and still yield an exportable page (main.rs only ever sends 0/1/2).
    let before = page.jpeg().len();
    assert!(
        page.apply(
            &ctx,
            Edits {
                crop: None,
                rotation: 0,
                mode: 99
            }
        ),
        "apply unknown mode must not crash"
    );
    assert!(page.jpeg().len() > 1000);
    let _ = before;
}

// ---------------------------------------------------------------------------
// 8. Multipage PDF export (order / orientation / colour) -- CTO artifact
// ---------------------------------------------------------------------------

#[test]
fn multipage_pdf_export() {
    init();
    let dir = outdir("multipage_pdf_export");
    let ctx = Context::default();

    // Page 1: desk sheet, auto-cropped by Vision (landscape).
    let p1 = Page::new(&ctx, open_fixture("desk_page1.png")).expect("desk page");
    let s1 = p1.size();

    // Page 2: portrait page, untouched (portrait, saturated corners).
    let p2 = Page::new(&ctx, open_fixture("portrait.png")).expect("portrait page");
    let s2 = p2.size();

    // Page 3: landscape sheet in B&W (landscape, neutral).
    let mut p3 = Page::new(&ctx, open_fixture("landscape.png")).expect("landscape page");
    assert!(
        p3.apply(
            &ctx,
            Edits {
                crop: p3.edits.crop,
                rotation: 0,
                mode: 2
            }
        ),
        "apply grayscale to page 3"
    );
    let s3 = p3.size();

    let pages = vec![p1, p2, p3];
    // Canonical artifact kept in target/ for CTO review.
    let artifact = target_dir().join("test-output").join("multipage-scan.pdf");
    std::fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    std::fs::write(&artifact, pdf(&pages)).expect("write artifact pdf");
    println!("multipage artifact: {}", artifact.display());

    let (count, sizes) = pdfinfo(&artifact);
    assert_eq!(count, 3, "expected 3 pages");
    let expected_sizes = [(842.0, 595.0), (595.0, 842.0), (842.0, 595.0)];
    for (i, exp) in expected_sizes.iter().enumerate() {
        let got = sizes[i];
        assert!(
            (got.0 - exp.0).abs() < 1.0 && (got.1 - exp.1).abs() < 1.0,
            "page {} size {:?}, expected {:?}",
            i + 1,
            got,
            exp
        );
    }

    let rendered = render(&artifact, &dir);
    assert_eq!(rendered.len(), 3);

    // Page 1 (desk): paper centre, markers at paper corners.
    let ppm1 = &rendered[0];
    assert_near(
        image_pixel(ppm1, s1[0], s1[1], 0.5, 0.5),
        PAPER,
        20,
        "multipage p1 centre must be paper",
    );
    assert_red(image_pixel(ppm1, s1[0], s1[1], 0.05, 0.06), "multipage p1 TL");
    assert_green(image_pixel(ppm1, s1[0], s1[1], 0.95, 0.06), "multipage p1 TR");
    assert_blue(image_pixel(ppm1, s1[0], s1[1], 0.95, 0.94), "multipage p1 BR");
    assert_orange(image_pixel(ppm1, s1[0], s1[1], 0.05, 0.94), "multipage p1 BL");

    // Page 2 (portrait): exact marker colours TL/TR/BR/BL.
    let ppm2 = &rendered[1];
    assert_near(image_pixel(ppm2, s2[0], s2[1], 0.07, 0.07), MARKER_RED, 30, "multipage p2 TL");
    assert_near(image_pixel(ppm2, s2[0], s2[1], 0.93, 0.07), MARKER_GREEN, 30, "multipage p2 TR");
    assert_near(image_pixel(ppm2, s2[0], s2[1], 0.93, 0.93), MARKER_BLUE, 30, "multipage p2 BR");
    assert_near(image_pixel(ppm2, s2[0], s2[1], 0.07, 0.93), MARKER_ORANGE, 30, "multipage p2 BL");

    // Page 3 (landscape B&W): neutral everywhere sampled.
    let ppm3 = &rendered[2];
    assert_gray(image_pixel(ppm3, s3[0], s3[1], 0.5, 0.5), 8, "multipage p3 centre");
    assert_gray(image_pixel(ppm3, s3[0], s3[1], 0.1, 0.15), 8, "multipage p3 upper-left");
    assert_gray(image_pixel(ppm3, s3[0], s3[1], 0.9, 0.85), 8, "multipage p3 lower-right");
    let c3 = image_pixel(ppm3, s3[0], s3[1], 0.5, 0.5);
    assert!(
        c3[0] < 150,
        "multipage p3 centre (ex-blue block) should be dark gray, got {c3:?}"
    );
}

// ---------------------------------------------------------------------------
// 9. Empty document edge case
// ---------------------------------------------------------------------------

#[test]
fn empty_pdf_header() {
    // main.rs refuses to save with no pages; pdf() itself must still not
    // panic and must emit a structurally framed file.
    let bytes = pdf(&[]);
    assert!(bytes.starts_with(b"%PDF"), "empty pdf header");
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"), "empty pdf EOF marker");
}
