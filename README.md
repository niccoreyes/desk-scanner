# Desk Scanner

Scan paper documents into clean, searchable PDFs with your Mac's built-in camera. No phone needed.

Lay a page on the desk in front of your keyboard, tilt the screen forward, and press **Space**. Desk Scanner finds the page, flattens it, removes shadows, and exports a multi-page PDF with offline text recognition.

## Features

- **Full camera picture.** Uses the built-in camera at its largest setting (1760 × 1328 on recent MacBook Pros) with Center Stage turned off, instead of Apple's cropped Desk View.
- **Live page outline.** Yellow means a page is found; green means it is steady and ready to capture. Skewed shapes, room corners and wrong proportions are rejected. Letter, A4 and Philippine long (8.5 × 13) pages are recognized, portrait or landscape.
- **Document enhancement.** Removes lid shadows and uneven light, whitens the paper and sharpens text. Modes: **Original**, **Color** (stamps and signatures keep their color), **Gray**, and **Black & white**.
- **Editing.** Rotate left or right, adjust the crop corners, reorder or delete pages, inspect at 100%.
- **Searchable PDF.** Offline text recognition runs in the background while you keep working. Optimized for Latin-script text.
- **Import.** Drop or import JPEG, HEIC, PNG or TIFF photos (⌘O).
- **Private.** Everything stays on your Mac. Pages live in memory until you export. The app asks before discarding unsaved pages.

## Requirements

- macOS 13 or later, Apple Silicon
- A built-in or external camera

## Install

Download `Desk-Scanner-macOS.zip` from the [latest release](../../releases/latest), unzip it and move **Desk Scanner.app** to Applications.

The app is signed locally, not notarized. The first time, right-click the app and choose **Open**, then confirm. Allow camera access when macOS asks.

## How to scan

1. Click **Start camera**.
2. Lay the page flat in front of the keyboard and tilt the screen forward until the whole page is in view. Keep **Upright (lid tilted)** on so the page reads the right way up.
3. Wait for the green outline, then press **Space** or the round button. Repeat for each page.
4. Click a page in the sidebar to rotate, crop or change the enhancement mode. Click **Camera** in the sidebar to go back to scanning.
5. Click **Export PDF** (⌘S) and choose where to save.

### Tips

- Use a darker desk or mat behind white paper, and even light without hard shadows.
- Fill as much of the frame as possible with the page: more pixels on the page means sharper text.
- Quit other apps using the camera (FaceTime, Zoom, Apple's Desk View). When the camera is shared, macOS gives every app a cropped picture. The preview label warns you when this happens.

## Build from source

You need Xcode Command Line Tools, a Rust toolchain with edition 2024 support, and Poppler for the PDF tests (`brew install poppler`).

```sh
git clone https://github.com/niccoreyes/desk-scanner.git
cd desk-scanner
./packaging/build-app.sh
open "dist/Desk Scanner.app"
```

Run the tests:

```sh
cargo test --release --locked
```

The tests use generated images and in-memory video buffers. They never use the camera. Test PDFs are written to `target/test-output/`.

## Project layout

| Path | What it holds |
|---|---|
| `src/main.rs` | Interface, page list, editor, export flow |
| `src/document.rs` | Pages, edits, PDF assembly and text recognition |
| `src/native.rs` | Rust bindings to the macOS code |
| `native.m` | Camera, live page detection, perspective correction, document enhancement |
| `quit.m`, `continuity.m` | Quit handling and photo import helpers |
| `packaging/` | App bundle script, icon, Info.plist, entitlements |
| `tests/` | Integration tests and image fixtures |

## Limitations

- The built-in camera tops out at about 2.3 megapixels. Apple does not let apps use the wider 12 MP view that its own Desk View setup screen shows.
- Text recognition is tuned for Latin-script languages. Check names and numbers against the page image.
- Each enhanced page takes about a second to process.

## Contributing

Bug reports, ideas and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
