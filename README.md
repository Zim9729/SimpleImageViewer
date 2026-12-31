# Simple Image Viewer (SimpleImageViewer)

[中文](README_CN.md)

A high-performance, cross-platform image viewer built with Rust. Designed for fast browsing of large photo libraries with a clean, customizable UI (Dark/Light/System themes), background music playback, and persistent settings.
 
![Screenshot](assets/screenshot.jpg)

---

## Features

- **Fast image loading** — background thread pre-loads adjacent images so navigation is instant. Includes high-performance WIC pipeline optimization for large portrait (rotated) JPEG images on Windows.
- **Image formats** — Common and modern stills, Photoshop documents, and camera RAW files (RAW is viewing-only).
  - **Still images** include JPEG (`.jpg`, `.jpeg`, `.jfif`, `.jpe`, `.jif`, `.jfi`), PNG, GIF, WebP, BMP (including DIB and RLE), TIFF, TGA / TARGA, PCX, SGI, WBMP / WBM, XBM, XPM, PNM (PBM, PGM, PPM, PAM), QOI and Farbfeld (`.ff`, `.farbfeld`).
  - **Legacy bitmaps and drawings** include Sun Raster (`.ras`), Amiga ILBM and Deluxe Paint PBM (`.iff`, `.lbm`), C64 Koala (`.koa`), raw one-dimensional Group 3 fax (`.g3`) and Apple QuickDraw (`.pct`, `.pict`). Windows renders WMF and EMF on white and rejects some print commands. Dr. Halo CUT uses grayscale without external palettes. Kodak Photo CD (`.pcd`) viewing and export use the 768 × 512 Base layer with orientation applied.
  - **Floating point and grayscale** include RGB and grayscale PFM with linear HDR values, plus 1–32 bit signed and unsigned PGX displayed as 8-bit grayscale. PFM thumbnails sample the mapped float data directly.
  - **JNG and MNG** support 8-bit JPEG color with optional alpha and common PNG/JNG frame animations. Complex objects, delta frames and loop controls are unsupported. Editing and copying use the current frame. JPEG-based Taobao images (`.tbi`) and WBMP-based wireless bitmaps (`.wap`) are also recognized.
  - **JPEG 2000** opens JP2 containers and J2K, J2C and JPC codestreams. The thumbnail strip requests reduced resolution. Editing and copying use the full image. JPEG 2000 encoding is unavailable.
  - **Icons and textures** include ICO, ICON, CUR, ICNS and DDS. DDS supports uncompressed surfaces, BC-compressed textures and cube maps. Texture arrays and volumes are unsupported. Set bits in XBM are black.
  - **Windows codecs** provide JPEG XR (`.jxr`, `.wdp`, `.hdp`) via WIC. An `.exif` file needs actual image content. HEICS, HEIFS, AVCI and AVCS attempt to open a primary image when the container and available codecs allow it.
  - **SVG and SVGZ** open as static images. The viewer renders thumbnails separately and uses the full canvas size for editing. Scripts and external images are ignored. The editor saves a raster copy.
  - **Modern & high-dynamic**: JPEG XL (`.jxl`), AVIF / AVIFS sequences (`.avif`, `.avifs`), OpenEXR (`.exr`), Radiance HDR (`.hdr`, `.pic`), HEIF / HEIC / HIF (including typical iPhone HEIC)
  - **Photoshop**: PSD & PSB with full blend-mode support (including Hue, Saturation, Color, Luminosity), vector mask support, accurate rendering of Bitmap, Indexed, Duotone, Multichannel, and Lab colour modes. A RAM safety check runs before loading large PSB documents, and high-bit-depth files render with accurate tone mapping.
  - **Camera RAW** uses 63 candidate extensions, including `.bmq`, `.cine`, `.cs1`, `.dc2`, `.dsc` and `.ia`. CINE opens a single still frame. Support depends on the camera and encoding. Examples include Canon (`.cr2`, `.cr3`), Nikon (`.nef`, `.nrw`), Sony (`.arw`), Fujifilm (`.raf`), Panasonic (`.rw2`), Olympus (`.orf`), Pentax (`.pef`), Hasselblad (`.3fr`), Phase One (`.iiq`), and more
- **HDR-capable rendering** — HDR-oriented presentation when the file carries HDR or extended brightness range; how strong it looks depends on an HDR-capable display and whether system HDR is enabled.
  - Ultra HDR JPEG and JPEGs with HDR metadata
  - Radiance HDR (`.hdr`)
  - OpenEXR (`.exr`)
  - TIFF encodes that retain extended range / higher bit depth
  - JPEG XL
  - AVIF / AVIFS
  - HEIF / HEIC / HIF
- **Gigapixel image support** — tiled rendering engine for ultra-high-resolution images (100MP+), including very large JPEG photos; only visible tiles are uploaded to GPU, with efficient memory management to keep VRAM usage constant
- **Image Printing** — print images directly from the app.
  - **Windows**: Uses the system native print wizard. Supports high-quality JPEG (95% quality) and automatic alpha flattening.
  - **macOS / Linux**: Automatically exports the image to a perfectly sized, margin-less PDF and opens it with the system default viewer for printing.
  - **Flexible Modes**: Print the entire image or just the currently zoomed-in "Visible Area" with precise cropping.
- **Theme Support** — choose between **Dark** (classic), **Light**, or **System** (follows OS preference) themes instantly via settings.
- **System Tray Integration** — optionally minimize the application to the system tray upon window close (cross-platform). Left-click the tray icon to restore the window, right-click for a context menu (Show Main Window / Settings / Exit), and automatically restore when opening images or launching new instances.
- **Viewing brightness** — Press `Ctrl + ↑` / `Ctrl + ↓` to adjust an SDR image by 5 points, or drag **Brightness** in the right-click menu. Press `Ctrl + Shift + 0` or click **Reset** to return to zero. Switching images clears the adjustment. The source file stays unchanged. Press `Ctrl + E` to carry the current brightness into the editor and save a copy.
- **Edit image** — Right-click an image and choose **Edit image**, or press `Ctrl + E`. Drag the brightness, contrast, saturation, and warmth sliders for a live preview. Toggle **Original colors** to compare. Crop, resize, then save a new file. Closing the editor discards unsaved changes.
  - **Export formats** include JPEG, PNG, WebP, BMP, TIFF, GIF, ICO, TGA, QOI, PAM, PPM, PGM and Farbfeld. Copies contain a single SDR frame without metadata. Farbfeld stores the 8-bit edit in 16-bit channels.
  - JPEG quality is adjustable. JPEG, PPM and PGM flatten transparent areas onto white. PGM converts to grayscale. GIF is limited to 256 colors and binary transparency. ICO scales the image proportionally to fit within 256 × 256 pixels. The editor shows its final dimensions.
- **Copy & Cut to Folder** — copy or move the currently viewed image to any folder via the context menu or new customizable hotkeys (`Ctrl + Shift + C` for copy, `Ctrl + Shift + X` for cut). Features a folder browser dialog that remembers path history, and removes the file from the viewer list on a successful cut. Overwrite starts off each time. A transfer to the same file or a hard link is rejected even when overwrite is on. A cross-volume move verifies a staged copy before publishing it and removing the source.
- **Windows defaults** — Press `F1` and open **System → Associate Formats** to see the effective application for each type and the count assigned to this copy. Filter for types that open elsewhere or have no default. Bulk selection and registration apply only to visible types. Registering adds this copy to **Open with**. Choose defaults per type in **Windows Default apps**, then return and refresh. The list shows extensions and does not certify every encoding.
- **Animated image playback** — animated GIF, APNG, and animated WebP play automatically with correct frame timing
- **Smooth navigation** — `A` / `D`, arrow keys or `PageUp`/`PageDown` for navigation, mouse wheel zoom, pan in 1:1 mode, `F5` to refresh the image list without losing your zoom/rotation or playing animations, and `Ctrl + O` to pick an image folder from the main window (without opening Settings)
- **Custom hotkeys** — rebind navigation, zoom, rotation, slideshow, printing, open-folder (`Ctrl + O`), and other actions from **Settings > Hotkeys**; supports keyboard shortcuts, mouse wheel actions, and modifier-assisted mouse button clicks. The defaults are listed in **Controls** below and can be changed at any time
- **Two scale modes** — *Fit to Window* (default) and *Original Size (1:1)*; toggle with `Z`
- **EXIF & XMP Metadata Display** — right-click an image to view detailed EXIF information or XMP properties. XMP extraction is optimized for fast, structured viewing of common tags (Creator, Copyright, Tool, etc.)
- **Pixel Inspector** — view real-time pixel coordinates and RGBA colors on hover, or select a custom region (Shift + Click) to inspect a detailed grid of pixel values.
- **Modal Dialogs** — metadata and settings dialogs now behave as true modals; background interactions are blocked with a visual dimmer for a focused experience
- **Distraction-Free Mode** — hide all on-screen display (OSD) texts via settings for a pure image view
- **Resume Viewing** — optionally remember the last viewed image and automatically resume from it on next launch
- **Auto-play Slideshow** — configurable interval (0.5 s – 1 h), with optional loop / stop-at-end and random-order playback
- **Background music** — high-fidelity playback for MP3, FLAC, OGG, WAV, AAC, M4A, **APE**; includes specialized **audio device auto-reconnection** on Windows. **Car audio logic for Previous Track**: first click restarts the track (if >3s played), second click jumps to the previous track.
- **CUE Sheet & Precise Navigation** — full support for `.cue` files (WAV+CUE, FLAC+CUE, etc.). Accurate track skipping based on `INDEX 01` timestamps is supported even for large single-file audio albums
- **Smart Metadata Extraction** — automatically extracts Title, Artist, and Track info from files. Supports built-in tags and external CUE descriptions
- **Enhanced Music HUD (OSD)** — minimalist overlay that automatically prioritizes track metadata (Index + Title) from CUE sheets or tags over raw filenames. 
- **Intelligent Auto-Hide** — the music HUD automatically fades away after 5 seconds of inactivity to keep your view unobstructed. It wakes up instantly on mouse movement or audio interaction.
- **5-Button Control Bar** — compact UI bar (⏮ ⏪ ▶/⏸ ⏩ ⏭) in the settings panel for physical music files and logical CUE tracks.
- **Real-time volume control** — slider in the settings panel, persisted between sessions
- **Recursive directory scan** — optionally include images in all sub-folders
- **Directory tree navigation** — browse folders in an embedded side panel or a separate window, with thumbnail previews and sortable image lists; jump to Desktop, Documents, drives, and network locations
- **Keep gallery folder on double-click** — optional Library setting that lets Explorer-opened images browse their own folder for the current session without replacing the saved gallery folder; folders chosen with **Pick** or the directory tree are still remembered
- **Camera RAW+JPEG pair handling** — optional Library setting with three modes for paired camera files: show both, hide RAW, or hide JPG/JPEG when both formats exist for the same shot
- **PSD/PSB+JPEG pair handling** — optional Library setting with three modes for paired Photoshop files: show both, hide PSD/PSB, or hide JPG/JPEG when both formats exist for the same name
- **RAW demosaicing mode (CPU / GPU)** — enable **High-Quality RAW preview** in **Settings > Display**, then choose **CPU** or **GPU** demosaicing. GPU mode uses compute shaders for faster full-resolution Bayer RAW on supported graphics hardware; Fuji X-Trans, Super CCD, non-square pixels (e.g. Nikon D1X), oversized images, or processing errors automatically fall back to CPU, and the OSD shows which path is actually running. RAW brightness varies by camera and scene — use `Ctrl + ↑` / `Ctrl + ↓` to adjust exposure (EV) as needed.
- **Set as Desktop Wallpaper**: Right-click on any image to set it as your wallpaper with various layout modes (Crop, Fit, Stretch, Tile, Center).
- **Atmospheric Transitions**: Professional dual-texture transitions including **Cross-Fade**, **Zoom & Fade**, **Slide**, **Push**, **Page Flip**, **Ripple (Water)**, **Curtain**, and a **Random** mode.
- **Customizable Duration**: Fluid animations with adjustable duration (50ms - 2000ms).
- **Audio Integration**: Play background music during your viewing session.
- **CJK filename rendering** — loads standard CJK fonts so Chinese, Japanese, and Korean characters in file paths display correctly
- **Persistent settings** — all preferences are saved to `siv_settings.yaml` next to the executable and restored on next launch
- **Session restore** — last image directory and music path are remembered and auto-loaded on startup
- **Full-screen mode** — toggle with `F11` or `F`; app always starts windowed (OS title bar visible)
- **Modern UI** — sleek two-column settings panel, click the background to quickly dismiss, and fully adjustable font sizes (12-32px)
- **Image Preloading Toggle** — optionally disable neighbor preloading to save resources
- **Jump to image** — press `G` to open a *Go to image…* dialog and jump directly to any index
- **Smart Format Detection** — automatically identifies the true image format even if the file extension is mismatched (e.g., a JPEG file incorrectly named as `.png`), ensuring robust loading for mislabeled files.
- **File Deletion** — press `Delete` to move the current image to the Recycle Bin/Trash, or `Shift + Delete` to permanently remove it (no confirmation dialog for speed)
- **Context menu** — right-click for built-in actions such as copy path, copy file, view EXIF/XMP, set wallpaper, rotate, and print
- **Custom context menu** — in **Settings > Context Menu**, reorder built-in items, add separators, show or hide entries, and add custom actions that launch an executable or a full command line (`%1` = current image path)
- **Multi-Language Support (i18n)** — UI automatically adapts to system language (English, Simplified Chinese, Traditional Chinese - Taiwan & Hong Kong) with fallback support, and can be manually overridden in the settings panel.
- **Advanced Crash Resilience & Diagnostics** — built-in global exception monitoring that captures localized diagnostic reports and automated clipboard support for simplified troubleshooting. Provides persistent crash logging even in fatal scenarios.

---

## Controls

| Key / Action | Effect |
|---|---|
| `Tab` | Toggle OSD (On-Screen Display) |
| `D` / `→` / `↓` / `PageDown` | Next image |
| `A` / `←` / `↑` / `PageUp` | Previous image |
| `Home` | First image |
| `End` | Last image |
| `+` / `=` / `-` | Zoom in / out |
| `*` (or `Numpad *`) / `Ctrl + 0` | Reset zoom & pan |
| `Mouse wheel up / down` | Zoom in / out |
| `Space` | Pause / Resume slideshow |
| `Z` | Toggle Fit ↔ Original size |
| `G` | Open *Go to image…* dialog (jump to index) |
| `F` / `F11` | Toggle full-screen |
| `F1` | Open Settings panel |
| `F5` | Refresh image file list |
| `Esc` | Exit full-screen / Close dialogs / Cancel region selection |
| `Shift + Left-Click` | Begin/complete pixel region selection |
| `Left-Click (bg)` | Close Settings panel |
| `Right-click` | Open context menu (Copy Path / Copy File / View EXIF / View XMP / Set Wallpaper / Print) |
| `Delete` | Move current image to Recycle Bin / Trash |
| `Shift + Delete` | Permanently delete current image (no Recycle Bin) |
| `Ctrl + E` (or `Cmd + E` on macOS) | **Edit image** and preview changes. Press `Esc` to leave the editor. |
| `Ctrl + P` (or `Cmd + P`) | **Print** current image (Full Image) |
| `F2` | Show or hide the classification panel |
| `1` – `5` / `Ctrl + Z` | Apply a default category / undo the last action with the panel open |
| `Ctrl + C` | Copy the current image to the clipboard |
| `Ctrl + Shift + C` | **Copy** current image to a specified directory |
| `Ctrl + Shift + X` | **Cut** (move) current image to a specified directory |
| `Ctrl + Shift + T` | **Minimize** the visible window to tray |
| `Ctrl + O` | **Open folder picker** to choose an image directory |
| `Ctrl + →` / `Ctrl + ←` | Rotate 90° CW / CCW |
| `Ctrl + ↑` / `Ctrl + ↓` | Raise / lower SDR brightness by 5 points or HDR exposure by **0.5 EV** |
| `Ctrl + Shift + 0` | Reset viewing brightness for the current SDR image |
| `Alt + Wheel Down / Up` | Rotate 90° CW / CCW |
| `Ctrl + Q` | Quit (Linux / macOS) |
| `Alt+F4` | Quit (Windows) |

#### Directory tree (when the folder tree has focus)

| Key | Effect |
|---|---|
| `←` | Move to parent folder (no-op at top-level roots) |
| `→` | Expand and open the first subfolder (loads children if needed) |
| `↑` | Previous sibling folder; if none, move to parent |
| `↓` | Next sibling folder; if none, move to the parent's next sibling |
| `F5` | Refresh the current folder's subfolder list (selection unchanged) |

Click a folder in the tree to give it keyboard focus. Click the image list to move focus there; click the main image area to return arrow keys / `F5` to the main window.

On macOS, **Cmd+Q** is the Quit item in winit's default application menu, not the in-app binding above. **Ctrl+Q** is the shortcut the viewer handles itself.

*Default shortcuts above can be remapped in **Settings > Hotkeys**.*

---

## Document, drawing and model previews

Drop a file into the viewer or use `Ctrl + O` to open its folder. These ten extensions on Windows are included in scans and thumbnails. They stay out of bulk image registration and retain their existing Windows defaults.

| Files | Preview support |
|---|---|
| PDF, AI | The Windows PDF engine displays PDF pages and AI artboards saved with **Create PDF Compatible File**. PostScript-only AI, password prompts and interactive content are unsupported. |
| OFD | Page rendering depends on available fonts, images and drawing commands. Viewing a page does not verify digital seals. |
| DWG, DXF, DWF | Windows renders common 2D entities and DWF sheets. External references, fonts, layouts, proxy objects and 3D entities may be missing. The toolbar identifies embedded previews for some DWG files and DWF packages without 2D sheets. |
| STEP, STP, STL, OBJ | STEP supports tessellatable boundary representation solids and some assemblies. STL supports ASCII and binary. OBJ reads vertices and faces without external materials or textures. Fan triangulation can misrepresent concave faces. |

Copy, edit and print use the current rendered page or model view. During a redraw the last requested action waits for that frame. Another view change or a failed render cancels it. Thumbnails use at most one worker. The most recent model can reuse geometry across rotations when the source and geometry each fit within 16 MiB.

Classification checks records on opening the panel. Large galleries are indexed in the background. Changed originals and missing or modified copies can be classified again. Superseded labels are retained in the JSON archive. For older tag-only records without fingerprints, the file present on first validation becomes the reference.

- **DWG / DXF sheets** — When the drawing has multiple recognizable rectangular frame blocks, the viewer opens the model overview first, then the sheets in reading order, detected adjacent annotation areas and available layouts. Use `A` / `D`, `↑` / `↓`, `PageUp` / `PageDown` or enter a page number. `←` / `→` switch files. The wheel zooms and HD renders the current view at higher resolution. On Windows, DWG and DXF vector views including the model overview support zoom up to 2048× the full-page raster dimensions (204800%). Point at a detail and scroll up. When you pause, the viewer redraws the visible area from vectors, up to 3840 pixels per side and 9 megapixels. The toolbar shows magnification and a redraw spinner when space permits. Press `Ctrl + 0` to reset. Embedded thumbnails cannot be refined. Editing, copying and printing use the full-page raster. Generated sheets are a viewing aid. Check the overview for unrecognized frames. Chinese labels use available system fonts. SHX metrics, special line types and text spacing can differ from the original CAD application.
- **Continuous PDF reading** — Multipage PDFs open in a vertical stack. Scroll with the wheel or drag the canvas or scrollbar. Use `Ctrl` + wheel to zoom around the pointer. Click the percentage or press `Ctrl + 0` to reset the reading scale. Turn off **Continuous** for single-page navigation and plain wheel zoom. Images and single-page PDFs keep their wheel bindings.
- **Page cache** — The viewer preloads nearby pages and retains up to five full page renders. More distant visible pages can use smaller previews. Editing, copying the image and printing wait for the full render of the page shown in the toolbar. Changing the target page cancels the waiting action.
- **Pages** — Click Previous or Next, enter a page number or use the default `PageUp` and `PageDown` bindings inside a multipage file. In multipage PDFs, `A` / `D` and `↑` / `↓` also turn pages. Use `←` / `→` to change files. Custom bindings and directory list focus take precedence.
- **Models** — Select a 3D view or one of six orthogonal views. Each toolbar arrow changes the camera angle by 15°. Mesh overlays triangle edges. Use the original CAD application for measurements.
- **Copy and edit** — HD renders again from the source. Pages normally use 2400 or 3840 pixels on the long side. Models use 1680 × 1260 or 3000 × 2250. Embedded previews retain their limited resolution. `Ctrl + C` copies rendered pixels and `Ctrl + E` exports a raster copy of the current page or view. Classification, file copy, move and deletion affect the entire source file.
- **Limits** — Inputs up to 256 MiB and models up to one million triangles. Up to two workers run concurrently with a 1 GiB limit per worker on Windows. The 35 second main view and 16 second thumbnail deadlines include queue time. Very complex or malformed files may fail to render.

## Classify and copy while viewing

1. Press `F2` or choose **Classify images** from the context menu. The panel starts in **Copy** mode and keeps the originals. Click a category or press `1` through `5` for Normal, Abnormal, Review, Blurry or Other. These shortcuts apply only while the panel is open.
2. Files go into `Classified/<category>` under the folder being browsed. Choose **Output folder** to use a shared location. Click **…** next to a category to change its name, color, shortcut or destination. Changes apply to future operations. Name collisions get a numbered suffix such as ` (2)` so existing files are preserved.
3. **Copy** and **Move** use the original file. **Move** removes the source after copying and advances automatically. **Tag only** records labels without copying any files. Turn off **Advance after labeling** to add several labels to one image. The **×** on a label removes the tag and keeps the files.
4. With the panel open, press `Ctrl + Z` to undo the most recent action for the current folder in this session, or use **Undo multiple**. Undo removes copies or restores moved originals. It stops if the contents have changed or a restore would overwrite a file.
5. **Filter** by category or unclassified images. **Resume** jumps to a pending image. The application stores categories, file paths, labels and progress in `siv_categories.json` beside the executable. Use **Export CSV** to save the current folder’s records to a new file. Check for private paths before sharing a portable installation.

Press `Ctrl + C` to copy the full frame to the clipboard with viewing brightness and rotation applied. Zoom, pan and overlays have no effect. On Windows, you can also paste the original file into Explorer for unadjusted SDR images. For rotated, brightness-adjusted or HDR images, paste the rendered frame in an application that accepts images. Clipboard pixels use 8-bit SDR. Images that exceed full-resolution decoding or memory limits may be unavailable for copying.

## Settings Panel (`F1`)

| Setting | Description |
|---|---|
| **Library** | Pick image folder with **Pick** or `Ctrl + O` (main window), recursive scan toggle, preload toggle, RAW+JPEG and PSD/PSB+JPEG pair handling (show both / skip primary / skip JPG-JPEG), keep the saved gallery folder unchanged when opening an image by double-click, and resume viewing toggle |
| **Display** | Full-screen toggle, scale-mode selector, OSD info visibility, **High-Quality RAW preview** toggle, and **Demosaicing Mode (CPU / GPU)** when HQ RAW is enabled |
| **Slideshow** | Enable auto-advance to next image, set interval, and toggle loop or random-order playback |
| **Background Music** | Enable music, pick file or folder, navigation controls (⏮ ⏪ ▶/⏸ ⏩ ⏭), and adjust volume |
| **Font & UI** | Choose system font family, interface size, and UI **Theme** (Dark/Light/System) |
| **Hotkeys** | Remap keyboard shortcuts, mouse wheel actions, and modifier-assisted mouse button bindings for major viewer actions |
| **Context Menu** | Customize the right-click menu: reorder built-in items, add separators, enable or disable entries, and add custom commands (`%1` = current image path) |
| **Language** | Manually switch between English, Simplified Chinese, and Traditional Chinese |
| **System** | Toggle minimizing to system tray on window close (cross-platform); *(Windows only)* register/unregister file type associations for the Windows "Open With" menu |


---

## Platform Support

| Platform | Status |
|---|---|
| Windows 10/11 (x64 / arm64) | ✅ Native support |
| Windows 7+ (x64) | ✅ Specialized Win7 x64 release package is compatible with Windows 7 and above* |
| macOS (Apple Silicon / Intel) | ✅ Native support |
| Linux (x64 / arm64) | ✅ Native support |

*\*Note for Windows 7: Requires **Service Pack 1 (SP1)**, **KB2670838** (Platform Update for Windows 7), and a GPU driver that supports **DirectX 11**.*

### HDR on Linux

Native HDR on Linux needs **Wayland** (not X11), an **HDR-capable monitor** with HDR turned on in your desktop (e.g. KDE Plasma), and **Settings (`F1`) > Display** — enable **Request native HDR surface** (restart if prompted).

HDR files still open without native HDR; the viewer falls back to **SDR tone mapping**. Use `Ctrl + ↑` / `Ctrl + ↓` to adjust exposure (EV).

**When to use [vk-hdr-layer](https://copr.fedorainfracloud.org/coprs/jackgreiner/vk-hdr-layer/) + `ENABLE_HDR_WSI=1`**

On Wayland, the GPU/driver must expose an HDR Vulkan swap chain. On **NVIDIA**, that often means the community **vk-hdr-layer** until the proprietary driver exposes HDR WSI extensions itself (see the table below). Launch with:

```bash
ENABLE_HDR_WSI=1 ./SimpleImageViewer
```

Example on Fedora:

```bash
sudo dnf copr enable jackgreiner/vk-hdr-layer
sudo dnf install vk-hdr-layer
ENABLE_HDR_WSI=1 ./SimpleImageViewer
```

**NVIDIA RTX 20xx and newer (Turing+)** with proprietary driver **595+** (e.g. RTX 50 series) usually work **without** vk-hdr-layer or `ENABLE_HDR_WSI`. On **550–590**, native HDR often still works with vk-hdr-layer + `ENABLE_HDR_WSI=1`. **Maxwell / Pascal / Volta** cards (e.g. GTX 750–1080 Ti) use the **580.xx legacy** driver branch and typically need vk-hdr-layer — they cannot install 595+ or 590+ mainline drivers. AMD and Intel Mesa stacks typically do not need vk-hdr-layer if the versions below are met.

**Verified working configurations**

| GPU | Driver / stack | Notes |
|---|---|---|
| AMD (GCN 3+) | Mesa RADV 25.1+ | |
| Intel (Gen 9+) | Mesa ANV 25.1+ | |
| NVIDIA Turing+ (RTX 20xx and newer) | Proprietary **595+** for native HDR without vk-hdr-layer; **550–590** often works with vk-hdr-layer + `ENABLE_HDR_WSI=1` | |
| NVIDIA Maxwell / Pascal / Volta (GTX 750–1080 Ti) | **580.xx legacy** branch + vk-hdr-layer + `ENABLE_HDR_WSI=1` | Cannot use 595+ or 590+ mainline drivers |

Check the OSD HDR line: **Native Wayland HDR** means native presentation is active; **SDR tone-mapped** means you are on the fallback path (vk-hdr-layer / `ENABLE_HDR_WSI=1` may still help on NVIDIA).

---

## Settings File

`siv_settings.yaml` is written next to the executable after the first run:

```yaml
recursive: false
last_image_dir: "D:\\Photos"
auto_switch: true
auto_switch_interval: 5.0
loop_playback: true
scale_mode: fit_to_window
play_music: true
music_path: "D:\\Music"
volume: 0.8
music_paused: false
show_music_osd: true
last_music_track: "D:\\Music\\Album\\CD1.flac"
font_family: "Microsoft YaHei"
font_size: 16.0
preload: true
language: "zh-CN"
theme: "system"
minimize_to_tray_on_close: false
last_copy_cut_dir: "D:\\Photos"
```

Delete the file to reset all settings to defaults.

---

## License

GNU General Public License v3 (GPL v3) — see [LICENSE](LICENSE).
