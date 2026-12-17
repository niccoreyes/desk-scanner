//! Offline OCR (Apple Vision) integration tests.
//!
//! Pipeline under test, all on generated fixtures (tests/fixtures/ocr/,
//! see generate_ocr_fixture.py) -- no camera, no private data, no network:
//! native image load -> process_page (crop/rotate) -> JPEG encode ->
//! Vision recognition (native.m ocr_jpeg bridge) -> document::pdf()
//! invisible text layer -> verified externally with Poppler
//! (pdftotext for extraction, pdftotext -bbox for placement, pdftoppm
//! for the rendered page).
//!
//! Run: cargo test --release --locked --test ocr
//! The sample searchable PDF is left at target/test-output/ocr/searchable.pdf.

#[path = "../src/document.rs"]
mod document;
#[path = "../src/native.rs"]
mod native;

use document::{pdf, recognize, Page};
use eframe::egui::Context;
use native::Image;
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
use std::time::Instant;

pub use document::Quad;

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
        .join(name)
}

fn ocr_fixture(name: &str) -> PathBuf {
    fixture("ocr").join(name)
}

fn open_path(path: &Path) -> Image {
    init();
    let cs = CString::new(path.to_str().expect("path is utf-8")).expect("no nul");
    Image::open(&cs).unwrap_or_else(|| panic!("fixture {} should open", path.display()))
}

fn outdir(test: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("test-output")
        .join(test);
    std::fs::create_dir_all(&dir).expect("create outdir");
    dir
}

fn pdftotext(pdf: &Path) -> String {
    let out = Command::new("pdftotext")
        .arg(pdf)
        .arg("-")
        .output()
        .expect("spawn pdftotext (install poppler to run these tests)");
    assert!(
        out.status.success(),
        "pdftotext failed on {}: {}",
        pdf.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// (xMin, yMin, xMax, yMax) in points, top-left origin, from `pdftotext -bbox`.
fn pdftotext_bbox_words(pdf: &Path) -> Vec<(String, f64, f64, f64, f64)> {
    let out = Command::new("pdftotext")
        .args(["-bbox"])
        .arg(pdf)
        .arg("-")
        .output()
        .expect("spawn pdftotext -bbox");
    assert!(out.status.success(), "pdftotext -bbox failed");
    let xml = String::from_utf8_lossy(&out.stdout);
    let mut words = Vec::new();
    for line in xml.lines() {
        if !line.contains("<word") {
            continue;
        }
        let attr = |k: &str| -> f64 {
            line.split(&format!("{k}=\""))
                .nth(1)
                .and_then(|s| s.split('"').next())
                .and_then(|s| s.parse().ok())
                .unwrap_or(f64::NAN)
        };
        let text = line
            .split('>')
            .nth(1)
            .and_then(|s| s.split('<').next())
            .unwrap_or("")
            .trim()
            .to_string();
        if !text.is_empty() {
            words.push((text, attr("xMin"), attr("yMin"), attr("xMax"), attr("yMax")));
        }
    }
    words
}

/// Minimal binary PPM (P6) reader -- pdftoppm's default output.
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
    assert_eq!(tokens[0], "P6");
    let w: usize = tokens[1].parse().expect("ppm width");
    let h: usize = tokens[2].parse().expect("ppm height");
    let need = w * h * 3;
    Ppm {
        w,
        h,
        px: data[i + 1..i + 1 + need].to_vec(),
    }
}

fn render_first_page(pdf: &Path, dir: &Path) -> Ppm {
    let prefix = dir.join("page");
    let status = Command::new("pdftoppm")
        .args(["-r", "72", "-f", "1", "-l", "1"])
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
    read_ppm(&files[0])
}

fn open_ocr_page(ctx: &Context) -> Page {
    Page::new(ctx, open_path(&ocr_fixture("ocr_text.png")))
        .expect("OCR fixture page should build")
}

// ---------------------------------------------------------------------------
// 1. Bridge: Vision recognizes the processed JPEG directly.
// ---------------------------------------------------------------------------

#[test]
fn ocr_bridge_recognizes_processed_jpeg() {
    init();
    let img = open_path(&ocr_fixture("ocr_text.png"));
    let processed = img.process(None, 0, 0).expect("process fixture");
    let jpeg = processed.encode().expect("encode fixture jpeg");

    let started = Instant::now();
    let lines = recognize(&jpeg);
    let elapsed = started.elapsed();
    println!("recognize {}x{} jpeg: {} lines in {:?}", processed.size()[0], processed.size()[1], lines.len(), elapsed);
    for l in &lines {
        println!("  conf={:.2} angle={:.1} rect={:?} {:?}", l.confidence, l.angle, l.rect, l.text);
    }

    assert!(!lines.is_empty(), "Vision must recognize the fixture text");
    let joined: String = lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
    assert!(joined.contains("Invoice"), "missing Invoice: {joined}");
    assert!(joined.contains("12345"), "missing 12345: {joined}");
    assert!(joined.contains("Friday"), "missing Friday: {joined}");
    // Latin names with accents must survive recognition; accept either the
    // accented or plain form depending on Vision's language correction.
    assert!(
        joined.contains("José") || joined.contains("Jose"),
        "missing Jose: {joined}"
    );
    assert!(
        joined.contains("García") || joined.contains("Garcia"),
        "missing Garcia: {joined}"
    );
    // Every line carries sane normalized geometry and confidence.
    for l in &lines {
        assert!(l.confidence >= 0.3, "low confidence kept: {l:?}");
        assert!(l.rect[2] > 0.0 && l.rect[3] > 0.0, "degenerate box: {l:?}");
        assert!(l.angle.is_finite(), "non-finite angle: {l:?}");
    }
    // The vertical sample, if recognized, must report a steep baseline.
    if let Some(v) = lines.iter().find(|l| l.text.contains("Vertical")) {
        assert!(
            v.angle.abs() > 45.0,
            "vertical line angle {:.1} must be steep: {v:?}",
            v.angle
        );
    }
}

// ---------------------------------------------------------------------------
// 2. Degenerate inputs degrade to no text, never a panic.
// ---------------------------------------------------------------------------

#[test]
fn ocr_fallback_on_garbage_and_empty() {
    assert!(recognize(&[]).is_empty(), "empty jpeg -> no lines");
    assert!(
        recognize(b"this is not a jpeg at all").is_empty(),
        "garbage bytes -> no lines"
    );
    assert!(
        recognize(&[0xff, 0xd8, 0xff, 0xd9]).is_empty(),
        "truncated jpeg -> no lines"
    );
}

// ---------------------------------------------------------------------------
// 3. Searchable PDF: extraction, accents, placement, invisibility.
// ---------------------------------------------------------------------------

#[test]
fn searchable_pdf_extracts_and_aligns() {
    init();
    let dir = outdir("ocr");
    let ctx = Context::default();
    let page = open_ocr_page(&ctx);

    let started = Instant::now();
    let bytes = pdf(std::slice::from_ref(&page));
    let elapsed = started.elapsed();
    assert!(bytes.starts_with(b"%PDF"));
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"));

    // Retained sample for visual review.
    let artifact = dir.join("searchable.pdf");
    std::fs::write(&artifact, &bytes).expect("write searchable pdf");
    println!("searchable pdf: {} ({} bytes), pdf() took {:?}", artifact.display(), bytes.len(), elapsed);

    // Invisible text uses rendering mode 3 (3 Tr) in the content stream.
    let stream_text = String::from_utf8_lossy(&bytes);
    assert!(stream_text.contains("3 Tr"), "expected invisible-mode text (3 Tr)");
    // The text layer is the standard 14 Helvetica (WinAnsiEncoding), never
    // a fake embedded font: CoreGraphics must not substitute or warn.
    assert!(stream_text.contains("/BaseFont /Helvetica"), "expected standard Helvetica font: missing /BaseFont /Helvetica");
    assert!(!stream_text.contains("DeskScannerOCR"), "legacy composite font name must not reappear");
    assert!(!stream_text.contains("/CIDToGIDMap"), "identity CIDToGIDMap must not reappear");
    assert!(!stream_text.contains("/Type0"), "composite Type0 font must not reappear");

    let extracted = pdftotext(&artifact);
    println!("pdftotext:\n{extracted}");
    assert!(extracted.contains("Invoice"), "extraction missing Invoice");
    assert!(extracted.contains("12345"), "extraction missing 12345");
    assert!(extracted.contains("Friday"), "extraction missing Friday");
    assert!(
        extracted.contains("José") || extracted.contains("Jose"),
        "extraction missing Jose (accented or plain): {extracted}"
    );
    assert!(
        extracted.contains("García") || extracted.contains("Garcia"),
        "extraction missing Garcia (accented or plain): {extracted}"
    );

    // Placement: "Invoice" sits near the top-left of the page, like the ink.
    let words = pdftotext_bbox_words(&artifact);
    assert!(words.iter().all(|w| w.1 >= 0. && w.2 >= 0. && w.3 <= 595. && w.4 <= 842.),
        "OCR word extends beyond the page: {words:?}");
    // PDFKit can discard off-page letters even if Poppler extracts them.
    let check = Command::new("swift").arg("-e").arg(r#"
        import PDFKit
        let doc = PDFDocument(url: URL(fileURLWithPath: CommandLine.arguments[1]))!
        for term in ["Invoice Number", "José García", "Amount", "Friday"] {
            precondition(!doc.findString(term, withOptions: []).isEmpty, "Missing: \(term)")
        }
    "#).arg(&artifact).output().expect("run PDFKit search");
    assert!(check.status.success(), "{}", String::from_utf8_lossy(&check.stderr));
    let invoice = words
        .iter()
        .find(|w| w.0 == "Invoice")
        .expect("bbox must contain Invoice");
    println!("Invoice bbox: {:?}", invoice);
    assert!(invoice.1 < 250.0, "Invoice xMin {} must be left-ish", invoice.1);
    assert!(invoice.2 < 250.0, "Invoice yMin {} must be top-ish (bbox is top-origin)", invoice.2);
    assert!(invoice.3 > invoice.1 && invoice.4 > invoice.2, "degenerate bbox");

    // Invisibility: the rendered page shows the scan, not extra ink. The
    // glyph strokes of "Invoice" are dark and the paper between lines is
    // white -- i.e. the render matches the source image, with no visible
    // text layer painted over it.
    let ppm = render_first_page(&artifact, &dir);
    assert!(ppm.w > 0 && ppm.h > 0);
    // Sample a small grid over the first line's band for dark glyph pixels.
    let mut dark = 0usize;
    let mut light = 0usize;
    for y in (ppm.h / 10)..(ppm.h / 5) {
        for x in (ppm.w / 20)..(ppm.w / 2) {
            let c = ppm.at(x, y);
            if c[0] < 80 && c[1] < 80 && c[2] < 80 {
                dark += 1;
            }
            if c[0] > 240 && c[1] > 240 && c[2] > 240 {
                light += 1;
            }
        }
    }
    assert!(dark > 100, "rendered page must show the scanned text strokes (dark={dark})");
    assert!(light > 100, "rendered page must keep white paper (light={light})");
}

// ---------------------------------------------------------------------------
// 4. Image-only fallback: a text-free page still exports a valid PDF.
// ---------------------------------------------------------------------------

#[test]
fn blank_page_falls_back_to_image_only() {
    init();
    let dir = outdir("ocr_blank");
    let ctx = Context::default();
    // portrait.png has colour blocks but no text.
    let page = Page::new(&ctx, open_path(&fixture("portrait.png"))).expect("portrait page");
    let bytes = pdf(std::slice::from_ref(&page));
    assert!(bytes.starts_with(b"%PDF"));
    let path = dir.join("blank.pdf");
    std::fs::write(&path, &bytes).expect("write blank pdf");

    let out = Command::new("pdfinfo")
        .arg(&path)
        .output()
        .expect("spawn pdfinfo");
    assert!(out.status.success());
    let info = String::from_utf8_lossy(&out.stdout);
    assert!(info.contains("Pages:           1"), "expected 1 page: {info}");

    let extracted = pdftotext(&path);
    assert!(
        extracted.trim().is_empty(),
        "blank colour page must extract no text, got: {extracted:?}"
    );
}
