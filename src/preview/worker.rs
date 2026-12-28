// Simple Image Viewer - A high-performance, cross-platform image viewer
// Copyright (C) 2024-2026 Simple Image Viewer Contributors
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! Isolated helper using the same executable. The parent supplies bytes over
//! stdin, never a path or a command line from inside a document.
use super::{DETAIL, DecodeCancelFlag, MAX_INPUT, Output, Request, Result};
use image::RgbaImage;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
mod pdf_session;
#[cfg(windows)]
pub(crate) use pdf_session::PdfSession;
const FLAG: &str = "--siv-render-preview-v1";
const MAGIC: &[u8; 4] = b"SIV1";

pub(crate) fn run_if_requested() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(FLAG)) {
        return false;
    }
    let result = (|| -> Result<()> {
        let arg = args
            .next()
            .and_then(|s| s.into_string().ok())
            .ok_or("No preview request")?;
        let request: Request = serde_json::from_str(&arg).map_err(|e| e.to_string())?;
        #[cfg(windows)]
        if super::vector_document(&request.ext)
            && args.next().as_deref() == Some(std::ffi::OsStr::new("reader-v1"))
        {
            return pdf_session::serve(request);
        }
        let mut bytes = Vec::new();
        let t = std::time::Instant::now();
        std::io::stdin()
            .lock()
            .take(MAX_INPUT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if std::env::var_os("SIV_PERF").is_some() {
            eprintln!(
                "[perf] oneoff-stdin {:.1}ms",
                t.elapsed().as_secs_f64() * 1000.
            );
        }
        let mut stdout = std::io::stdout().lock();
        if args.next().as_deref() == Some(std::ffi::OsStr::new("mesh-v1"))
            && super::is_model(&request.ext)
        {
            let (&kind, payload) = bytes.split_first().ok_or("Missing geometry")?;
            if kind > 1 || !(12..=super::model::MAX_CACHE).contains(&payload.len()) {
                return Err("Invalid geometry".into());
            }
            let (output, cache) =
                super::model::render_mesh(&request, payload, kind == 1, kind == 0)?;
            send(&mut stdout, &output)
                .and_then(|_| stdout.write_all(&cache))
                .map_err(|e| e.to_string())
        } else {
            let t = std::time::Instant::now();
            let output = super::render(&request, &bytes)?;
            if std::env::var_os("SIV_PERF").is_some() {
                eprintln!(
                    "[perf] oneoff-render {:.1}ms",
                    t.elapsed().as_secs_f64() * 1000.
                );
            }
            let t = std::time::Instant::now();
            let r = send(&mut stdout, &output).map_err(|e| e.to_string());
            if std::env::var_os("SIV_PERF").is_some() {
                eprintln!(
                    "[perf] oneoff-send {:.1}ms",
                    t.elapsed().as_secs_f64() * 1000.
                );
            }
            r
        }
    })();
    if result.is_err() {
        std::process::exit(2)
    }
    true
}

fn send(mut out: impl Write, render: &Output) -> std::io::Result<()> {
    out.write_all(MAGIC)?;
    let (w, h) = render.pixels.dimensions();
    for value in [
        w,
        h,
        render.logical.0,
        render.logical.1,
        render.pages,
        render.triangles,
        render.embedded as u32,
    ] {
        out.write_all(&value.to_le_bytes())?;
    }
    out.write_all(render.pixels.as_raw())?;
    out.flush()
}

fn receive(mut input: impl Read, req: &Request) -> Result<Output> {
    let mut header = [0u8; 32];
    input.read_exact(&mut header).map_err(|e| e.to_string())?;
    if &header[..4] != MAGIC {
        return Err("Unexpected preview response".into());
    }
    let [w, h, lw, lh, pages, triangles, embedded] = std::array::from_fn(|i| {
        u32::from_le_bytes(header[(i + 1) * 4..(i + 2) * 4].try_into().unwrap())
    });
    if w == 0
        || h == 0
        || w > lw
        || h > lh
        || lw.max(lh) > DETAIL
        || embedded > 1
        || req.thumbnail.is_some_and(|n| w.max(h) > n.max(1))
        || (req.thumbnail.is_none() && (w, h) != (lw, lh))
    {
        return Err("Invalid preview size".into());
    }
    req.page(pages)?;
    let mut data = vec![0u8; (w * h * 4) as usize];
    input.read_exact(&mut data).map_err(|e| e.to_string())?;
    let pixels = RgbaImage::from_raw(w, h, data).ok_or("Invalid pixel buffer")?;
    Ok(Output {
        pixels,
        logical: (lw, lh),
        pages,
        triangles,
        embedded: embedded != 0,
    })
}

#[cfg(windows)]
fn limit(child: &Child) -> Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::{Foundation::HANDLE, System::JobObjects::*};
    // SAFETY: the local OwnedHandle is the only owner of the new job. Windows
    // copies the limit structure during the call. The Child owns its process.
    unsafe {
        let job = CreateJobObjectW(None, None).map_err(|e| e.to_string())?;
        let owned = OwnedHandle::from_raw_handle(job.0);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        info.BasicLimitInformation.ActiveProcessLimit = 1;
        info.ProcessMemoryLimit = 1024 * 1024 * 1024;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&info) as u32,
        )
        .map_err(|e| e.to_string())?;
        AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())).map_err(|e| e.to_string())?;
        Ok(owned)
    }
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Geometry {
    ext: String,
    source: Vec<u8>,
    faces: std::sync::Arc<[u8]>,
}
static LAST_MODEL: parking_lot::Mutex<Option<Geometry>> = parking_lot::Mutex::new(None);

fn model_exchange(
    req: &Request,
    file: std::fs::File,
    mut stdin: impl Write,
    mut stdout: impl Read,
) -> Result<Output> {
    let mut source = Vec::new();
    file.take(super::model::MAX_CACHE as u64 + 1)
        .read_to_end(&mut source)
        .map_err(|e| e.to_string())?;
    if source.len() > super::model::MAX_CACHE {
        return Err("Model changed".into());
    }
    let hit = LAST_MODEL
        .lock()
        .as_ref()
        .filter(|m| m.ext == req.ext && m.source == source)
        .map(|m| m.faces.clone());
    stdin
        .write_all(&[u8::from(hit.is_some())])
        .and_then(|_| stdin.write_all(hit.as_deref().unwrap_or(&source)))
        .map_err(|e| e.to_string())?;
    drop(stdin);
    let output = receive(&mut stdout, req)?;
    if hit.is_none() {
        let mut faces = Vec::new();
        stdout
            .take(super::model::MAX_CACHE as u64 + 1)
            .read_to_end(&mut faces)
            .map_err(|e| e.to_string())?;
        if !faces.is_empty()
            && faces.len() <= super::model::MAX_CACHE
            && faces.len() == output.triangles as usize * 72
        {
            *LAST_MODEL.lock() = Some(Geometry {
                ext: req.ext.clone(),
                source,
                faces: faces.into(),
            });
        }
    }
    Ok(output)
}

// A warm vector reader keeps one process open even between page requests.
// Bound total helpers to two and allow at most one background thumbnail.
#[derive(Default)]
struct Slots {
    total: u8,
    thumbnail: bool,
}
static RUNNING: parking_lot::Mutex<Slots> = parking_lot::Mutex::new(Slots {
    total: 0,
    thumbnail: false,
});

struct Slot {
    thumbnail: bool,
}
impl Slots {
    fn claim(&mut self, thumbnail: bool) -> bool {
        if self.total >= 2 || (thumbnail && self.thumbnail) {
            return false;
        }
        self.total += 1;
        self.thumbnail |= thumbnail;
        true
    }

    fn release(&mut self, thumbnail: bool) {
        self.total -= 1;
        if thumbnail {
            self.thumbnail = false;
        }
    }
}
impl Slot {
    fn acquire(thumbnail: bool) -> Option<Self> {
        RUNNING.lock().claim(thumbnail).then(|| Self { thumbnail })
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        RUNNING.lock().release(self.thumbnail);
    }
}

fn isolated(
    req: &Request,
    file: std::fs::File,
    cancel: &DecodeCancelFlag,
    exe: &Path,
) -> Result<Output> {
    let started = Instant::now();
    let expired = || {
        cancel.is_cancelled()
            || started.elapsed()
                >= Duration::from_secs(if req.thumbnail.is_some() { 16 } else { 35 })
    };
    let _slot = loop {
        if let Some(slot) = Slot::acquire(req.thumbnail.is_some()) {
            break slot;
        }
        if expired() {
            return Err("Preview cancelled or queue timed out".into());
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    if expired() {
        return Err("Preview cancelled or queue timed out".into());
    }
    let cache_model = super::is_model(&req.ext)
        && req.thumbnail.is_none()
        && file
            .metadata()
            .is_ok_and(|m| m.len() <= super::model::MAX_CACHE as u64);
    let mut cmd = Command::new(exe);
    cmd.arg(FLAG)
        .arg(serde_json::to_string(req).map_err(|e| e.to_string())?)
        .env("RAYON_NUM_THREADS", "2")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    if cache_model {
        cmd.arg("mesh-v1");
    }
    let mut child = Process(cmd.spawn().map_err(|e| e.to_string())?);
    #[cfg(windows)]
    let _job = limit(&child.0)?;
    let mut stdin = child.0.stdin.take().ok_or("Preview input missing")?;
    let stdout = child.0.stdout.take().ok_or("Preview output missing")?;
    // The worker reads to EOF before returning a frame. Keep the watchdog
    // independent of pipe I/O so even a stalled decoder can be cancelled.
    let request = req.clone();
    let io = std::thread::Builder::new()
        .name("preview-pipe".into())
        .spawn(move || {
            if cache_model {
                return model_exchange(&request, file, stdin, stdout);
            }
            std::io::copy(&mut file.take(MAX_INPUT + 1), &mut stdin).map_err(|e| e.to_string())?;
            drop(stdin);
            receive(stdout, &request)
        })
        .map_err(|e| e.to_string())?;
    loop {
        if expired() {
            return Err("Preview cancelled or timed out".into());
        }
        if let Some(status) = child.0.try_wait().map_err(|e| e.to_string())? {
            if !status.success() {
                return Err(format!("Preview process {status}"));
            }
            return io.join().map_err(|_| "Preview pipe failed")?;
        }
        std::thread::sleep(Duration::from_millis(12));
    }
}

use std::path::Path;
pub(super) fn load(
    req: &Request,
    file: std::fs::File,
    cancel: &DecodeCancelFlag,
) -> Result<Output> {
    crate::loader::check_decode_cancel_str(Some(cancel.as_atomic()))?;
    #[cfg(test)]
    {
        // A Rust test executable enters libtest rather than the viewer main.
        // Integration runs can exercise the actual packaged worker.
        if let Some(exe) = std::env::var_os("SIV_TEST_PREVIEW_EXE") {
            return isolated(req, file, cancel, Path::new(&exe));
        }
        let mut data = Vec::new();
        file.take(MAX_INPUT + 1)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        super::render(req, &data)
    }
    #[cfg(not(test))]
    isolated(
        req,
        file,
        cancel,
        &std::env::current_exe().map_err(|e| e.to_string())?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn warm_reader_allows_one_thumbnail_but_never_three_helpers() {
        let mut slots = Slots::default();
        assert!(slots.claim(false));
        assert!(slots.claim(true));
        assert!(!slots.claim(true));
        assert!(!slots.claim(false));
        slots.release(false);
        assert!(!slots.claim(true));
        assert!(slots.claim(false));
        slots.release(true);
        assert!(slots.claim(false));
        assert!(!slots.claim(false));
        slots.release(false);
        slots.release(false);
        assert_eq!(slots.total, 0);
    }

    #[test]
    fn reply_requires_bounded_pixels_and_consistent_dimensions() {
        let mut req = Request {
            ext: "ofd".into(),
            view: Default::default(),
            thumbnail: Some(2),
        };
        let image = Output::page(RgbaImage::new(2, 1), (4, 2), 2);
        let mut buf = Vec::new();
        send(&mut buf, &image).unwrap();
        assert_eq!(receive(&buf[..], &req).unwrap().pixels, image.pixels);
        assert!(receive(&buf[..buf.len() - 1], &req).is_err());
        req.thumbnail = None;
        assert!(receive(&buf[..], &req).is_err());
        req.thumbnail = Some(2);
        buf[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(receive(&buf[..], &req).is_err());
    }
}
