# WinDirStat Rust (FLTK port)

WinDirStat built using rust and fltk (Windows OS only).

- scans folders much faster. improved multi-threading logic.
- fixing support for initial folder from argument.
- portable, no installation, single file, plus optional ini settings file. static build with MSVC, with minimal dependencies.
- tree-map is KDirStat-style, with flat fills. Free space / unknown space pseudo-items for drive roots (`GetDiskFreeSpaceExW`).
- all the normal functionality (click to focus, recycle/delete, open in explorer).

<hr/>

this is still under development,  
the graphics isn't as good as it uses just the default "table" like fill,  
and does not apply color mapping correctly (or what you'll expect to see "correctly", there is no "no same color near each other" which renders a lot more color variations, and no gradient fill),  
the `FindFirstFileExW` is a lot faster but the I/O is limited by real conditions,  
so no amount of parallelism and additional multi-threading would help (still, I've tried),  
only slight improvements are removal of repeating evaluation of folder and files,  
as splitting large folder's readout content over multiple-threads (but the improvement is minor).  
I had few fixes but most of the work done was migration and trying to clone the UI with only simplified FLTK GUI.  
there are still leftovers, the exe is linked against external DLL files (see below) and lack graphics icon in the Window.  
fine details would be added later, sadly I didn't bother gradually git commit the changes as they were added 😁..

<hr/>

rust toolchain automatically identifies all the needed environment variations for building  
you only need to have Visual Studio (2026 community) with C++ desktop development.  
it will use its MSVC and cmake and ninja (still fltk build IS SLOW!)

as for standards, the 2024 rust code standards is used, so raw Win API are in `bindings.rs`,  
with `unsafe extern "system"` declarations pinned with `#[link_name]`, and each is wrapped with safe helper  
that reports `GetLastError` through `anyhow`, the rest of the crate is safe Rust.  
The only external crates are minimal `anyhow` and `fltk` (with `default-features = false` and only the features this app needs).

<hr/>

### Windows DLL linking

| DLL                                | Symbols                                 | Why it is present                                          |
|------------------------------------|-----------------------------------------|------------------------------------------------------------|
| `KERNEL32.dll`                     | file/drive APIs, heap, sync fallbacks   | scanner, settings, startup                                 |
| `USER32.dll`                       | window/message/input APIs               | FLTK Windows driver                                        |
| `GDI32.dll`                        | drawing/font APIs                       | FLTK rendering                                             |
| `SHELL32.dll`                      | `SHFileOperationW`, `ShellExecuteExW`   | recycle bin and shell actions                              |
| `COMDLG32.dll`                     | `GetOpenFileNameW`                      | folder picker                                              |
| `COMCTL32.dll`                     | `_TrackMouseEvent`                      | FLTK mouse-leave/`FL_LEAVE` tracking                       |
| `ole32.dll`                        | `OleInitialize`, drag/drop entry points | FLTK initializes OLE and registers drop targets            |
| `ntdll.dll`                        | NT file APIs used by Rust std           | Rust std file I/O                                          |
| `api-ms-win-core-synch-l1-2-0.dll` | `WaitOnAddress`, `WakeByAddress*`       | Rust std thread parking used by scanner threads and `join` |



- `bcryptprimitives.dll` (`ProcessPrng`):  
it was linked because the scanner's extension lookup used `HashMap`,  
whose default hasher seeds itself from the OS.  
The lookup is a `BTreeMap` now, so the linker drops Rust's `RandomState` code and the import disappears.  

- `WS2_32.dll` (`select`, `__WSAFDIsSet`):  
FLTK's Windows driver always compiles its socket support, but this app never calls `Fl::add_fd`.  
`src/bindings.rs` provides no-op shims,  
so the import library is never pulled in.  
the code paths are never executed.

- `COMCTL32`, `ole32`, and `api-ms-win-core-synch-l1-2-0` are genuinely used at runtime and are kept.  
FLTK could be compiled with `NO_TRACK_MOUSE` to drop `COMCTL32`,  
but that would stop `FL_LEAVE` from firing when the pointer leaves the top-level window.  
`ole32` is initialized unconditionally by FLTK's display driver.  
The synch DLL is part of Rust's thread parker; any Rust program that spawns and joins threads imports it.

<hr/>


### Usage

```
windirstat.exe [optional path]
```

- with no argument - the last folder/drive from settings is scanned.
- with a folder argument - that folder is scanned immediately.
- with a file argument, its parent folder is scanned and the file is selected.
- During a scan the status bar shows live file/folder/byte counts and the current path, plus a progress bar. Drive-root scans use a determinate percentage based on the volume's used space. folder scans use an animated bar.
- The progress bar is shown while scanning even if the status bar is hidden.
- Settings (last folder, sort order, panel visibility, window size) are saved to an INI named after the executable (`windirstat-rs.ini`), created next to it on first run. The app has no third-party DLLs or registry dependencies; delete the INI to reset to defaults.

## Notes / limitations

- Treemap cells are flat-filled; WinDirStat's per-pixel cushion shading is not reproduced.
- Right-to-left file names are drawn without bidi reordering (FLTK limitation).
- Free/unknown space is only computed for drive roots.
- Scanning uses a custom Win32 directory enumerator (`FindFirstFileExW`), which returns size and timestamps with each directory entry and avoids a metadata syscall per file. Directories are walked by a pool of background threads; the UI thread only receives progress and completion messages.
- Junctions and directory symlinks are not descended into, so scans never loop.
- No automated tests yet.



