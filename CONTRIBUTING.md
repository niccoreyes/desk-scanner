# Contributing to Desk Scanner

Thanks for helping. Every change reaches `main` through a pull request. `main` is protected, so nobody pushes to it directly.

## Two ways to contribute

### 1. Issue first (recommended for bigger changes)

1. [Open an issue](../../issues/new/choose) with the **Bug report** or **Feature request** form.
2. Wait for a quick reply if you're unsure about the approach.
3. Open a pull request and link the issue in its description, for example `Closes #12`. GitHub closes the issue when the pull request merges.

### 2. Pull request only (fine for small fixes)

Skip the issue and open a pull request straight away. Describe the problem and your fix in the description. The pull request template asks for exactly this.

## Making a change

1. Fork the repository and create a branch from `main`:
   ```sh
   git checkout -b fix/short-description
   ```
2. Build and run the app:
   ```sh
   ./packaging/build-app.sh && open "dist/Desk Scanner.app"
   ```
3. Run the tests before you push:
   ```sh
   cargo test --release --locked
   ```
4. Push your branch and open a pull request against `main`.

## Pull request checklist

- The description explains **what** changed and **why**, and links an issue if there is one (`Closes #N`).
- `cargo test --release --locked` passes. The automated check runs it on every pull request.
- Interface changes include a screenshot or short recording.
- Image-processing changes include a before/after example. Use generated or non-sensitive documents only; never attach scans of personal documents.
- One topic per pull request.

## Review and merging

- Each pull request needs one approving review and a passing build check.
- Review comments must be resolved before merging.
- Pull requests are squash-merged, so the title becomes the commit message. Write it as a short sentence: "Fix crop handles on rotated pages".

## Coding notes

- Rust code lives in `src/`; macOS camera and image code is Objective-C in `native.m`.
- Keep heavy work (detection, enhancement, export) off the interface thread.
- Add or update a test in `tests/` or the `#[cfg(test)]` modules when you change behavior.
- Tests must not require a camera; use the fixtures in `tests/fixtures/`.

## Reporting security or privacy problems

Please don't open a public issue. Use GitHub's **Report a vulnerability** button on the Security tab instead.
