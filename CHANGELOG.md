# Changelog

## 1.1.0

The stability release.

**Fixed**
- Locking the PC, a UAC prompt or a monitor going to sleep no longer stops or breaks a running split. Decisions wait until you're back on the desktop.
- After sleep, the split starts again once you've unlocked, instead of failing on the lock screen.
- A graphics driver reset or update no longer freezes the screen on the last picture: Panes notices and starts the split again.
- Moving or resizing a split display (Win+P, Display settings, another monitor plugged in) restarts the split cleanly instead of drawing in the wrong place. A game changing a piece's resolution is fine.
- Stopping puts your layout back even when a monitor was plugged in or out meanwhile.
- If Panes crashes or is closed by force while splitting, the next start puts your displays back. Crashes are written to `logs\crash-*.txt`.
- The mouse wall comes back by itself if Windows drops it under heavy load.
- Windows that end up on the hidden display, fully or partly (Win+Shift+Arrow, restoring from the taskbar, apps that remember their position), are moved onto the pieces.
- Two splits running at once no longer garble each other's picture.
- Settings can no longer be corrupted by two saves at once; an unreadable settings file is kept as a backup instead of being overwritten.
- "Open settings folder" and "Open log folder" work.
- The installer's "Start Panes when I sign in" choice is kept.
- Starting again right after stopping no longer times out.
- Works around timing quirks of Parsec's driver, measured on real hardware: it ignored a removal sent too soon after adding (leaving screens behind) and refused new screens right after removals. Panes now paces itself, and retries once if the driver still refuses.
- Splits whose pieces need a stand-in resolution no longer fail when the larger stand-in would reach over a neighbouring monitor: the pieces grow away from it. A layout that can't work is refused before any screen is added, not after.
- Quitting hides the tray icon at once.

**Faster**
- Stopping restores your screen right away; the virtual displays are removed in the background, and Panes is ready again at once.
- Changing settings while splitting switches over in place when the number of pieces stays the same: a second or two instead of a full restart.

**New**
- Panes learns how many virtual displays the driver really takes on your PC and tells you before starting, instead of failing halfway.
- The diagnostics report includes the newest crash report and the driver limit.
- One-file installer: it downloads the free Parsec display driver straight from Parsec when it's missing. A portable zip is still available.
- About page: links to the project, updates and the issue tracker.
- `Panes.exe` runs on a clean Windows install (no Visual C++ runtime needed).

## 1.0.1

- Two identical monitors are told apart by their connector, so each keeps its own split.

## 1.0.0

- Panes: a redesigned settings app, smoother start and stop under a still image, matching display scaling, and a new name and icon. Based on Virtual Desktop Display by Tihomir Selak.
