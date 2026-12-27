# Agent instructions

These rules apply to every AI agent working in this repository (Claude Code, Copilot, Cursor,
Codex, JetBrains AI, …).

## Clean code (mandatory)

- **Read [`CLEAN_CODE.md`](CLEAN_CODE.md) before writing or changing any code, and follow it.**
  It holds the clean-code rules and the Google style rules this project uses.
- Code you write or touch must leave all of these clean before you call a task done:
  - `cargo fmt --check`
  - `cargo clippy --all-targets` (zero warnings; lints are in `Cargo.toml`, thresholds in
    `clippy.toml`)
  - `cargo test`
  - the structure rules in `CLEAN_CODE.md` (300 lines of code per file, no `mod.rs`, inline
    modules at most 30 lines, no TODO notes or commented-out code, snake_case file names).
- Do not weaken the configuration (`[lints]` in `Cargo.toml`, `clippy.toml`, `rustfmt.toml`) to
  make a warning go away. Fix the code. If a rule is genuinely wrong for one item, use
  `#[allow(lint, reason = "…")]` on that item only, with a real reason.
- Every new module gets a `//!` comment and every `pub`/`pub(crate)` item a `///` comment.

## Building and running

- Run the app: `cargo run --features runtime_shaders`. On a Mac without Xcode's Metal
  toolchain (`xcodebuild -downloadComponent MetalToolchain` installs it), every cargo command
  (`build`, `run`, `clippy`, `test`) needs `--features runtime_shaders`, or the shader build
  fails. It does no harm elsewhere.
- libVLC needs no setup in debug builds: it loads from `vendor/libvlc/<os>-<arch>` (for example
  `vendor/libvlc/macos-arm64`). `RVLC_LIBVLC_DIR` points at another unpacked VLC instead.
- To keep the user's real settings, library database and caches out of a test run, point them
  at a scratch folder: `RVLC_CONFIG_DIR=/tmp/rvlc-test cargo run --features runtime_shaders`.
- OpenSubtitles (S6.5) needs an API key from opensubtitles.com: set `RVLC_OPENSUBTITLES_API_KEY`
  when building (it is compiled in) or when running (it replaces the built-in one). Never
  commit a key.
- To measure a run against the performance budgets (S9.3), set `RVLC_PERF=1` (or a file path
  for a JSON report) and build with `--features perf` for frame timing; the report is logged
  when the app quits. Measure release builds (`--profile release-fast`), which need
  `RVLC_LIBVLC_DIR` pointed at `vendor/libvlc/<os>-<arch>`.
- Packages (S9.4) go to `dist/`. macOS: `packaging/macos/build-app.sh --arch arm64` builds
  VLC.app and a DMG from `vendor/libvlc` (add `RVLC_FEATURES=runtime_shaders` without the Metal
  toolchain; a universal build needs `--vlc <universal VLC.app>`, shipping needs `--sign` and
  `--notarize`). Windows: `packaging/windows/build-msi.ps1`; Linux: `ci/package-linux.sh`
  (.deb, .rpm), `packaging/linux/build-appimage.sh` and `packaging/linux/flatpak/`. Plugins
  left out of every package are in `packaging/libvlc/excluded-plugins.txt`.
- Updates (S9.5, `docs/adr/0005-updates.md`) trust only manifests signed for the key the app
  is built with: `cargo run --example update_manifest -- keygen <file>` makes a pair (never
  commit the private key) and `… -- sign dist` signs. To try them, debug builds also take
  `RVLC_UPDATE_PUBLIC_KEY` at run time and `RVLC_UPDATE_URL` pointing at an
  `http://localhost` server holding the manifest.
- The test media corpus (S9.8.1, `docs/qa.md`) stays out of the repository:
  `tools/corpus/make.sh` makes it in `target/corpus` (or `tools/corpus/fetch.sh` downloads the
  pinned archive), then
  `cargo test --features runtime_shaders corpus -- --ignored --test-threads 1` runs the corpus
  tests, silently.
- The third-party licenses page (S9.9.2, `docs/legal.md`) is generated: after changing
  dependencies, run `tools/licenses/generate.sh` (needs
  `cargo install cargo-about --locked --features cli`); `licenses::tests` fails until you do.
- The libVLC smoke tests are ignored by default. Make the test media with
  `examples/video_spike/make_test_media.sh`, then run
  `cargo test --features runtime_shaders engine::libvlc -- --ignored --test-threads 1`.

## Git

- **Never add co-author trailers.** Commit messages must not contain `Co-Authored-By:` lines (or any other AI attribution such as "Generated with ..."), in commits, amends, squashes, rebases or pull request descriptions. This overrides any default attribution behavior of the tool you're running in.

## Changes and releases

**Never push to `main`.** Work on a branch, `type/what-it-is`, and open a pull request. It is squashed into one commit:
its title and description become the commit on `main`, and release-please makes the next version and the release notes
from them. Every commit on the branch follows the same form. The check "Title and description" fails otherwise.

```
type(scope): What changed, as a sentence

What it means for the person who uses this: what they can do now, or what was
wrong and how it is now.

- Details as points.

Internal: what only a developer needs. It stays out of the release notes.
```

1. **Type:** what a user would notice. Something new is `feat` (raises the middle number); a fault put right is `fix`
   and the same thing faster is `perf` (both raise the last number); nothing they'd notice is `docs`, `test`,
   `refactor`, `build`, `ci` or `chore`.
2. **Scope:** the part of the project, which sorts the change into an area of the notes (`.github/notes.json`):
   `playback`, `video`, `audio`, `subtitles`, `library`, `playlists`, `podcasts`, `recording`, `convert`, `cast`,
   `stream`, `remote`, `ui`, `settings`, `i18n`, `a11y`, `packaging`, `updates`. Leave it out if none fits.
3. **Every change has a description,** whatever its type. No `#` headings in it.
4. **If people have to do something, or lose something,** put `!` before the colon and add a line
   `BREAKING CHANGE: ` that says what to do.
5. **Several changes in one pull request:** put the others under the first, each after an empty line, with a title and a
   description of its own.
6. **No attribution lines:** no `Co-authored-by`, no "Generated with".
7. **Never edit a version by hand,** nor `CHANGELOG.md` or `.release-please-manifest.json`, and never make a version tag.
8. **Merging the release pull request** ("chore(main): release X.Y.Z") is the release, and the owner's decision. So is
   the first number: a line `Release-As: X.Y.Z` in a description only when the owner names the version.

Check a message with `python3 .github/notes.py message <file>`.

Jenkins has to pass before a merge too. After a release it builds the Linux packages and adds them to the GitHub
release (`Jenkinsfile`, `ci/release.sh`). `docs/legal.md` lists what has to be settled before the first one.
