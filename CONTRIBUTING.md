# Contributing to Panes

Thanks for helping! Panes is a small hobby project, so keep changes focused.

**Reporting a bug.** [Open an issue](https://github.com/omarh4zim/panes/issues/new/choose) using the bug report form. Paste the diagnostics from **General → Troubleshooting → Copy diagnostics**; they answer most questions at once.

**Changing code.**

1. Build and check on Windows with stable Rust (MSVC):
   ```
   cargo fmt
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```
2. Splitting changes the real display setup, so test those changes on real hardware. Start, stop, rotate, quit, then check that your layout comes back. `examples/driver_check.rs` tells you whether the display driver is healthy.
3. Describe in the pull request what you changed, and how you tested it on which displays.

**The display driver** has timing rules of its own (see the pacing notes in `src/vdd/parsec.rs`). Don't add or remove virtual displays faster than it allows.
