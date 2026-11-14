<p align="center">
  <img src="web/logo.svg" width="92" alt="Panes logo">
</p>

<h1 align="center">Panes</h1>

<p align="center">
  <b>Split one monitor into several real monitors on Windows.</b><br>
  Share half your ultrawide in Teams. Go fullscreen in one piece. Snap windows inside each one.
</p>

<p align="center">
  <a href="https://github.com/omarh4zim/panes/releases/latest"><img src="https://img.shields.io/github/v/release/omarh4zim/panes?style=flat-square&label=version&color=3478F6" alt="Latest version"></a>
  <a href="https://github.com/omarh4zim/panes/releases"><img src="https://img.shields.io/github/downloads/omarh4zim/panes/total?style=flat-square&color=6E5BFF" alt="Downloads"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?style=flat-square&logo=windows&logoColor=white" alt="Windows 10 and 11">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/omarh4zim/panes?style=flat-square&color=18C8F0" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/price-free-2EA44F?style=flat-square" alt="Free">
</p>

<p align="center">
  <a href="https://github.com/omarh4zim/panes/releases/latest"><img src="https://img.shields.io/badge/Download_for_Windows-3478F6?style=for-the-badge&logo=windows&logoColor=white" height="42" alt="Download for Windows"></a>
</p>

<p align="center">
  <img src="docs/images/hero.svg" width="100%" alt="One ultrawide screen becomes three real monitors">
</p>

---

## Why Panes?

Window snapping tools (like FancyZones) only arrange windows. To Windows and your apps it is still **one** monitor. Panes turns each piece into a **real monitor**, so everything that cares about monitors just works:

| | Snapping tools | **Panes** |
| --- | :---: | :---: |
| Tidy window layouts | ✅ | ✅ |
| Maximize and Win+Arrow inside a piece | ✅ | ✅ |
| **Share just one piece** in Teams, Zoom, Discord, Slack or OBS | ❌ | ✅ |
| **Fullscreen** a video or game in one piece, keep working in the others | ❌ | ✅ |
| A taskbar on every piece (Windows' "show taskbar on all displays") | ❌ | ✅ |

**Made for** ultrawide and super-ultrawide monitors, big 4K screens, streamers, and anyone who screen-shares on calls without showing everything.

## Screenshots

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/splits-dark.png">
    <img src="docs/images/splits-light.png" width="88%" alt="Choosing a layout for an ultrawide monitor">
  </picture>
</p>

<table>
  <tr>
    <td width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/overview-dark.png">
        <img src="docs/images/overview-light.png" alt="Overview: your displays and one big start button">
      </picture>
    </td>
    <td width="50%">
      <img src="docs/images/general-dark.png" alt="General settings">
    </td>
  </tr>
  <tr>
    <td align="center"><sub>Your displays at a glance, one button to start</sub></td>
    <td align="center"><sub>Light and dark themes that follow Windows</sub></td>
  </tr>
</table>

## Features

- 🧩 **Layouts in one click:** Halves, Thirds, Focus, Sidebar, Center Stage, Quarters, Columns, Rows, or your own proportions. Drag the dividers; they snap to ½, ⅓ and ¼ and show the size in pixels.
- 🖥️ **Every monitor:** split one display or several at once, landscape or portrait.
- ✨ **Smooth start and stop:** a still image hides the rearranging, and windows keep their exact place.
- 🔤 **Same text size:** the pieces get the Windows scaling of the display they come from.
- 🔌 **Auto-split:** plug in a monitor and it splits by itself; unplug it and your layout comes back.
- ⚡ **Quick changes:** change the layout while splitting and Panes switches over in about two seconds.
- 🛡️ **Safe by design:** nothing is saved to Windows' display settings, and Panes is built to recover from a crash, the lock screen, sleep or a graphics driver reset. It puts your layout back, or starts the split again.
- ⌨️ **Shortcuts:** start or stop with <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>S</kbd>, rotate the pieces with <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>W</kbd>, or record your own.
- 🩺 **Troubleshooting built in:** recent activity, plain-language tips and one-click diagnostics for bug reports.
- 🔒 **Private:** no account, no ads, no telemetry. The only download is the display driver, straight from Parsec.

## Install

1. **Download** [`Panes-Setup`](https://github.com/omarh4zim/panes/releases/latest) and run it.
2. If Windows says **"Windows protected your PC"**, click **More info → Run anyway**. Panes is free, and that warning shows for apps without a paid code-signing certificate.
3. Setup installs Panes and, if needed, the free **Parsec Virtual Display Driver**, downloaded straight from Parsec. Approve the Windows prompt.
4. In Panes, click a display, pick a layout, press **Save**, then the big **Start** button. Panes lives in the tray, next to the clock.

<details>
<summary><b>No installer? Portable version, winget, requirements</b></summary>

- **Portable:** download the `…-portable.zip` from [Releases](https://github.com/omarh4zim/panes/releases/latest), unzip it anywhere and run `Panes.exe`. Click **Install Driver** on the Overview page.
- **Driver by hand:** if the driver download ever fails, run `winget install Parsec.ParsecVDD` in a terminal.
- **Requirements:** Windows 11, or Windows 10 21H2 or later, on x64 (tested on Windows 11). The settings window uses the Microsoft Edge WebView2 Runtime, which Windows 11 already has.
- Coming from *Virtual Desktop Display*? Panes imports its settings on the first start.

</details>

## How it works

```
 Your ultrawide (3440×1440)                 What Windows and your apps see
┌──────────────────────────────┐           ┌─────────┬──────────────┬─────────┐
│                              │   Panes   │ Display │  Display 2   │ Display │
│                              │  ───────► │    1    │  1720×1440   │    3    │
│                              │           │         │              │         │
└──────────────────────────────┘           └─────────┴──────────────┴─────────┘
```

1. **Virtual monitors:** Panes asks the Parsec Virtual Display Driver for one virtual monitor per piece, each exactly the size of its piece.
2. **Capture and draw:** each virtual monitor is captured on the GPU and drawn onto your real monitor in its place, so you see all the pieces as one screen.
3. **Out of the way:** the real monitor is moved aside and covered by that picture. A cursor wall keeps the mouse off it, and any window that lands there is moved onto the pieces.
4. **Clean up:** stopping puts your displays back exactly as they were.

## Good to know

- **Latency:** about one frame extra. Fine for work, video and casual games; not for competitive gaming.
- **Protected video** (Netflix and other DRM content) can't be captured and shows black in a piece.
- **How many pieces:** up to 8 in total, but Parsec's driver may take fewer on your PC (5 on our test laptop). Panes learns the limit the first time and tells you.
- **Starting** takes about 3 seconds per piece, because the driver adds monitors one at a time. Stopping is instant.
- **Admin prompts and the lock screen** appear on your *main* display. If you split your main display, they land on a virtual piece that Windows draws where Panes can't show it: type your PIN or press <kbd>Alt</kbd>+<kbd>Y</kbd> without seeing them, or make a display you don't split your main one.
- **Resolutions:** the driver has many sizes built in and room for 5 custom ones, which Panes adds for you (one Windows prompt). If more are needed, Panes uses the next larger size and scales it, which looks slightly softer.
- No HDR and no touch input on the pieces.

## FAQ

<details>
<summary><b>Is it really free? What's the catch?</b></summary>

It's free and open source (MIT). No ads, no account, no telemetry, no paid tier.
</details>

<details>
<summary><b>Is the display driver safe?</b></summary>

The Parsec Virtual Display Driver is made and signed by Parsec Cloud, Inc. Panes downloads it from Parsec's own server and checks the file before running it. You can uninstall it any time in Windows Settings → Apps.
</details>

<details>
<summary><b>Why does Windows show a warning when I run Setup?</b></summary>

SmartScreen warns about apps that aren't signed with a paid certificate. Panes is a free hobby project, so it isn't. The source is all here, and every release is built by GitHub Actions from this code.
</details>

<details>
<summary><b>Something went wrong. What do I do?</b></summary>

Open **General → Troubleshooting** in Panes and click **Copy diagnostics**, then [open an issue](https://github.com/omarh4zim/panes/issues/new/choose) and paste it. If your displays ended up in the wrong place, just start Panes again: it notices and puts your layout back. Windows Settings → System → Display can fix the arrangement by hand too.
</details>

<details>
<summary><b>How do I uninstall it?</b></summary>

Windows Settings → Apps → **Panes** → Uninstall. It closes Panes (restoring your layout) and offers to delete your settings. The Parsec driver is a separate app you can remove the same way. For the portable version, quit Panes from the tray, turn off **Open at Login**, and delete `Panes.exe`, `%APPDATA%\Panes\` and `%LOCALAPPDATA%\Panes\`.
</details>

<details>
<summary><b>For power users: files and command-line flags</b></summary>

Settings and logs live in `%APPDATA%\Panes\`: `config.toml`, `status.json`, `logs\panes.log.<date>` and `logs\crash-*.txt`.

| Flag | Meaning |
| --- | --- |
| *(none)* | Tray app (opens the settings on first run) |
| `--settings` | Only the settings window |
| `--cli` | Console mode: starts the splits; Ctrl+C stops them |
| `--seconds N` | Like `--cli`, but stops after N seconds |
| `--register-modes "1720x1440@60,…"` | Internal elevated helper that writes the custom resolutions |
</details>

## Building from source

```
cargo build --release      # target\release\Panes.exe
cargo test
cargo clippy --all-targets -- -D warnings
powershell -File installer\build.ps1   # target\installer\Panes-Setup.exe (needs Inno Setup 6)
```

Stable Rust with the MSVC toolchain, on Windows. The settings window is plain HTML, CSS and JavaScript in `web/`, embedded in the exe (no Node, no build step). To preview it in a browser with sample data, serve `web/` (for example `python -m http.server --directory web`) and open `index.html?s=ready#overview`; the scenarios are `fresh`, `ready`, `needs`, `running`, `error`, `offline` and `ultrawide`. `examples/driver_check.rs` and `examples/vdd_cycle.rs` test the display driver on your PC.

Contributions are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md).

## Credits and license

MIT License; see [LICENSE](LICENSE), [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt).
Panes is based on [Virtual Desktop Display](https://github.com/Tihi321/virtual-desktop-display) by Tihomir Selak, and talks to the driver the way [parsec-vdd](https://github.com/nomi-san/parsec-vdd) by Nguyen Duy shows.
The Parsec Virtual Display Driver is separate software by Parsec Cloud, Inc., under Parsec's own terms.
