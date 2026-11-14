# Third-party notices

Panes includes or builds on the following software.

## Virtual Desktop Display

Panes is based on [Virtual Desktop Display](https://github.com/Tihi321/virtual-desktop-display)
by Tihomir Selak, released under the MIT License (see [LICENSE](LICENSE)).

## Preact and htm

`web/vendor/preact-htm.js` is the standalone bundle from `htm@3.1.1`
(`htm/preact/standalone.module.js`), which contains:

- **Preact**, Copyright (c) 2015-present Jason Miller. MIT License.
- **htm**, Copyright 2018 Google LLC. Apache License, Version 2.0
  (<https://www.apache.org/licenses/LICENSE-2.0>).

## Rust crates

The Rust crates compiled into `Panes.exe` (for example `wry`, `windows`,
`serde`, `toml` and `tracing`) are used under their own licenses, mostly MIT
or Apache-2.0. Their full license texts are in
[THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt), which ships with every
release. Regenerate it with `python tools/third_party_licenses.py`.

## Parsec Virtual Display Driver

Panes uses the Parsec Virtual Display Driver, which is **not** included. It is
downloaded from Parsec at the user's request and remains under Parsec's own
terms.
