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

//! One document per helper. Only framed bytes and page numbers cross the pipe.
use super::*;
use crate::loader::DecodedImage;
use crate::preview::{Region, View, windows_pdf::Document};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use std::{
    fs::File,
    os::windows::process::CommandExt,
    sync::{Arc, Mutex},
};

fn perf(stage: &str, start: std::time::Instant) {
    if std::env::var_os("SIV_PERF").is_some() {
        eprintln!(
            "[perf] {stage} {:.1}ms",
            start.elapsed().as_secs_f64() * 1000.
        );
    }
}
pub(super) fn serve(req: Request) -> Result<()> {
    let boot = std::time::Instant::now();

    let mut input = std::io::stdin().lock();
    let mut out = std::io::stdout().lock();
    let mut length = [0; 8];
    input.read_exact(&mut length).map_err(|e| e.to_string())?;
    let n = u64::from_le_bytes(length);
    if !(12..=MAX_INPUT).contains(&n) {
        return Err("Invalid PDF size".into());
    }
    let mut data = vec![0; n as usize];
    let t = std::time::Instant::now();
    input.read_exact(&mut data).map_err(|e| e.to_string())?;
    perf("stdin-read", t);
    let mut sheet_frames = Vec::new();
    let pdf_compatible = |bytes: &[u8]| {
        bytes[..bytes.len().min(1024)]
            .windows(5)
            .any(|s| s == b"%PDF-")
    };
    // Apply the same archive limits and embedded-preview distinction as
    // the initial load, including if a file was replaced between reads.
    if req.ext == "dwf" && crate::preview::windows_pdf::dwf_preview(&req, &data)?.is_some() {
        return Err("Embedded DWF requires a bitmap preview".into());
    }
    if !matches!(req.ext.as_str(), "pdf" | "ai") {
        // The PDF pipeline's one-time initialization is content-independent.
        // Pay it on a background thread while the CAD conversion occupies the
        // main thread, instead of letting it hit the first user-visible page.
        crate::preview::windows_pdf::warmup_runtime();
        let t = std::time::Instant::now();
        let converted = crate::preview::windows_pdf::cad_pdf_sheets(&req.ext, &data)?;
        data = converted.0;
        sheet_frames = converted.1;
        perf("cad-convert", t);
    }
    if !pdf_compatible(&data) {
        return Err("Invalid PDF".into());
    }
    let t = std::time::Instant::now();
    let mut doc = Document::open(&data)?;
    doc.set_sheet_frames(sheet_frames);
    perf("pdf-open", t);
    perf("session-boot", boot);
    drop(data);
    drop(input);
    // This thread only reads the stream. The document and its pages stay on
    // the WinRT thread. A cancel always refers to the last submitted draw.
    let (tx, commands) = bounded(1);
    let reader = std::thread::Builder::new()
        .name("reader-commands".into())
        .spawn(move || read_commands(&mut std::io::stdin().lock(), req, tx))
        .map_err(|e| e.to_string())?;
    while let Ok((req, region, mode, cancel)) = commands.recv() {
        let t = Instant::now();
        let render = |fast| doc.draw_interruptible(&req, fast, region, Some(&cancel));
        let output = render(true).or_else(|err| {
            if cancel.is_empty() {
                render(false)
            } else {
                Err(err)
            }
        });
        if !cancel.is_empty() {
            out.write_all(CANCELLED)
                .and_then(|_| out.flush())
                .map_err(|e| e.to_string())?;
            perf("draw-cancelled", t);
            continue;
        }
        let output = output?;
        perf(&format!("draw-p{}-m{}", req.view.page, mode), t);
        let t = Instant::now();
        send(&mut out, &output).map_err(|e| e.to_string())?;
        perf("send", t);
    }
    reader
        .join()
        .map_err(|_| "Reader command thread failed".to_owned())?
}

const CANCELLED: &[u8; 4] = b"SIVC";
const CANCEL: u8 = 4;
type Draw = (Request, Option<Region>, u8, Receiver<()>);

fn read_commands(input: &mut impl Read, mut req: Request, tx: Sender<Draw>) -> Result<()> {
    let mut active: Option<Sender<()>> = None;
    let mut command = [0; 5];
    while input.read(&mut command[..1]).map_err(|e| e.to_string())? != 0 {
        input
            .read_exact(&mut command[1..])
            .map_err(|e| e.to_string())?;
        if command[4] == CANCEL {
            if let Some(cancel) = &active {
                let _ = cancel.try_send(());
            }
            continue;
        }
        req.view.page = u32::from_le_bytes(command[..4].try_into().unwrap());
        req.view.detail = command[4] == 1;
        req.thumbnail = (command[4] == 2).then_some(768);
        let region = match command[4] {
            0..=2 => None,
            3 if req.ext != "pdf" && crate::preview::vector_document(&req.ext) => {
                let mut coords = [0; 6];
                for n in &mut coords {
                    let mut buf = [0; 4];
                    input.read_exact(&mut buf).map_err(|e| e.to_string())?;
                    *n = u32::from_le_bytes(buf);
                }
                let region = Region(coords);
                if !region.valid() {
                    return Err("Invalid CAD region".into());
                }
                Some(region)
            }
            _ => return Err("Invalid render mode".into()),
        };
        let (cancel, rx) = bounded(1);
        active = Some(cancel);
        if tx.send((req.clone(), region, command[4], rx)).is_err() {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(ext: &str) -> Request {
        Request {
            ext: ext.to_owned(),
            view: View::default(),
            thumbnail: None,
        }
    }

    #[test]
    fn cancelled_region_does_not_cancel_the_following_page() {
        let mut input = vec![0, 0, 0, 0, 3];
        let area = Region([1000, 2000, 500000, 600000, 124, 92]);
        for value in area.0 {
            input.extend(value.to_le_bytes());
        }
        input.extend([0, 0, 0, 0, CANCEL, 1, 0, 0, 0, 1]);
        for ext in ["ai", "dwf", "dwg", "dxf"] {
            let (tx, rx) = bounded(2);
            read_commands(&mut &input[..], request(ext), tx).unwrap();
            let (_, region, _, cancel) = rx.recv().unwrap();
            assert_eq!(region, Some(area));
            assert!(cancel.try_recv().is_ok());
            let (req, region, _, cancel) = rx.recv().unwrap();
            assert!(cancel.is_empty());
            assert!(region.is_none());
            assert_eq!(req.view.page, 1);
            assert!(req.view.detail);
        }
        for (ext, bytes) in [("pdf", &input[..]), ("ai", &input[..24])] {
            let (tx, _) = bounded(2);
            assert!(read_commands(&mut &bytes[..], request(ext), tx).is_err());
        }
        input[5..9].copy_from_slice(&u32::MAX.to_le_bytes());
        let (tx, _) = bounded(2);
        assert!(read_commands(&mut &input[..], request("dwf"), tx).is_err());
    }

    #[test]
    fn real_drawing_cancellation_reuses_the_worker_and_keeps_reply_alignment() {
        let Some(sample) = std::env::var_os("SIV_TEST_PREVIEW_DWG") else {
            return;
        };
        assert!(std::env::var_os("SIV_TEST_PREVIEW_EXE").is_some());
        let path = Path::new(&sample);
        let session = PdfSession::default();
        let overview = || {
            session
                .load(path, View::default(), true, &DecodeCancelFlag::new())
                .unwrap()
        };
        let pid = || session.0.lock().unwrap().as_ref().unwrap()._process.0.id();
        let first = overview();
        let original = pid();
        for _ in 0..3 {
            let stop = DecodeCancelFlag::new();
            let detail = View {
                detail: true,
                ..View::default()
            };
            let result = std::thread::scope(|scope| {
                scope.spawn(|| {
                    std::thread::sleep(Duration::from_millis(20));
                    stop.cancel();
                });
                session.load(path, detail, false, &stop)
            });
            assert!(
                matches!(result, Err(ref message) if message == crate::loader::DECODE_CANCELLED)
            );
            assert_eq!(pid(), original);
            let next = overview();
            // WinRT may round an antialiased edge one shade differently
            // between consecutive draws of the same page. Validate coverage
            // and intensity without dumping the entire drawing on failure.
            assert_eq!((next.width, next.height), (first.width, first.height));
            let mut changed = 0usize;
            for (a, b) in first
                .rgba()
                .chunks_exact(4)
                .zip(next.rgba().chunks_exact(4))
            {
                assert_eq!(a[3], b[3]);
                if a != b {
                    changed += 1;
                    assert!(a.iter().zip(b).all(|(&x, &y)| x.abs_diff(y) <= 2));
                    let ink = |pixel: &[u8]| pixel[..3].iter().any(|&v| v < 200);
                    assert_eq!(ink(a), ink(b));
                }
            }
            assert!(
                changed * 1000 < first.rgba().len() / 4,
                "{changed} changed pixels"
            );
            assert_eq!(pid(), original);
        }
    }

    #[test]
    fn real_reader_and_directory_thumbnail_can_share_the_two_slots() {
        if std::env::var_os("SIV_TEST_PREVIEW_EXE").is_none() {
            return;
        }
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/preview/fixtures/pages.pdf");
        let cancel = DecodeCancelFlag::new();
        let session = PdfSession::default();
        let first = session.load(&path, View::default(), true, &cancel).unwrap();
        assert_eq!(first.width, 768);
        let (thumb, _) = crate::preview::load(&path, View::default(), Some(96), &cancel).unwrap();
        assert_eq!(thumb.width, 96);
        let other = View {
            page: 1,
            ..View::default()
        };
        let second = session.load(&path, other, true, &cancel).unwrap();
        assert_ne!(first.rgba(), second.rgba());
    }
}

enum CommandMessage {
    Draw(Request, Option<Region>),
    Cancel,
}
struct Pipe {
    _process: Process,
    _job: std::os::windows::io::OwnedHandle,
    _slot: Slot,
    tx: Sender<CommandMessage>,
    rx: Receiver<Result<Option<Output>>>,
}
impl Pipe {
    fn start(req: &Request, file: File, n: u64, slot: Slot) -> Result<Self> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        #[cfg(test)]
        let exe = std::env::var_os("SIV_TEST_PREVIEW_EXE")
            .map(std::path::PathBuf::from)
            .unwrap_or(exe);
        let mut process = Process(
            Command::new(exe)
                .arg(FLAG)
                .arg(serde_json::to_string(req).map_err(|e| e.to_string())?)
                .arg("reader-v1")
                .env("RAYON_NUM_THREADS", "2")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .creation_flags(0x08000000)
                .spawn()
                .map_err(|e| e.to_string())?,
        );
        let job = limit(&process.0)?;
        let mut input = process.0.stdin.take().ok_or("Missing PDF input")?;
        let mut output = process.0.stdout.take().ok_or("Missing PDF output")?;
        let (tx, commands) = bounded::<CommandMessage>(2);
        let (sent, pending) = bounded(1);
        let (results, rx) = bounded(1);
        std::thread::Builder::new()
            .name("pdf-pipe".into())
            .spawn(move || {
                if input.write_all(&n.to_le_bytes()).is_err()
                    || std::io::copy(&mut file.take(n), &mut input).ok() != Some(n)
                {
                    return;
                }
                while let Ok(command) = commands.recv() {
                    let CommandMessage::Draw(req, area) = command else {
                        if input.write_all(&[0, 0, 0, 0, CANCEL]).is_err() {
                            break;
                        }
                        continue;
                    };
                    let mut message = Vec::with_capacity(29);
                    message.extend_from_slice(&req.view.page.to_le_bytes());
                    if let Some(region) = area {
                        message.push(3);
                        for n in region.0 {
                            message.extend_from_slice(&n.to_le_bytes())
                        }
                    } else {
                        message.push(if req.thumbnail.is_some() {
                            2
                        } else {
                            req.view.detail as u8
                        });
                    }
                    if input.write_all(&message).is_err() {
                        break;
                    }
                    if sent.send(req).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        // Reading a large frame can block. Keep the input side available to
        // interrupt the current render while the reply is outstanding.
        std::thread::Builder::new()
            .name("pdf-results".into())
            .spawn(move || {
                while let Ok(req) = pending.recv() {
                    let mut magic = [0; 4];
                    if output.read_exact(&mut magic).is_err() {
                        break;
                    }
                    let result = if &magic == CANCELLED {
                        Ok(None)
                    } else {
                        receive(magic.as_slice().chain(&mut output), &req).map(Some)
                    };
                    if results.send(result).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            _process: process,
            _job: job,
            _slot: slot,
            tx,
            rx,
        })
    }
}
#[derive(Clone, Default)]
pub(crate) struct PdfSession(Arc<Mutex<Option<Pipe>>>);
impl PdfSession {
    pub(crate) fn load(
        &self,
        path: &Path,
        view: View,
        overview: bool,
        cancel: &DecodeCancelFlag,
    ) -> Result<DecodedImage> {
        self.load_region(path, view, overview, None, cancel)
    }
    pub(crate) fn load_region(
        &self,
        path: &Path,
        view: View,
        overview: bool,
        area: Option<Region>,
        cancel: &DecodeCancelFlag,
    ) -> Result<DecodedImage> {
        let thumbnail = overview.then_some(768);
        #[cfg(test)]
        if std::env::var_os("SIV_TEST_PREVIEW_EXE").is_none() {
            return crate::preview::load(path, view, thumbnail, cancel).map(|x| x.0);
        }
        let req = Request {
            ext: path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase(),
            view,
            thumbnail,
        };
        let start = Instant::now();
        let check = || -> Result<()> {
            if cancel.is_cancelled() {
                return Err(crate::loader::DECODE_CANCELLED.into());
            }
            if start.elapsed() >= Duration::from_secs(35) {
                return Err(rust_i18n::t!("preview.timed_out").to_string());
            }
            Ok(())
        };
        let cad = req.ext != "pdf";
        let error = || {
            if cad {
                rust_i18n::t!("preview.cad_error").to_string()
            } else {
                rust_i18n::t!("preview.pdf_error").to_string()
            }
        };
        let mut cache = loop {
            check()?;
            if let Ok(c) = self.0.try_lock() {
                break c;
            }
            std::thread::sleep(Duration::from_millis(6));
        };
        let warm = cache.is_some();
        let pipe = if let Some(p) = cache.take() {
            p
        } else {
            let file = File::open(path).map_err(|e| e.to_string())?;
            let meta = file.metadata().map_err(|e| e.to_string())?;
            if !meta.is_file() || !(12..=MAX_INPUT).contains(&meta.len()) {
                return Err(rust_i18n::t!("preview.input_limit").to_string());
            }
            let slot = loop {
                check()?;
                if let Some(slot) = Slot::acquire(false) {
                    break slot;
                }
                std::thread::sleep(Duration::from_millis(12));
            };
            Pipe::start(&req, file, meta.len(), slot).map_err(|_| error())?
        };
        pipe.tx
            .send(CommandMessage::Draw(req, area))
            .map_err(|_| error())?;
        let out = loop {
            if let Err(reason) = check() {
                if !warm || !cancel.is_cancelled() {
                    return Err(reason);
                }
                // A completed frame racing cancellation is just as safe to
                // discard as SIVC. Only reuse a pipe after draining its reply.
                let grace = Duration::from_secs(35)
                    .saturating_sub(start.elapsed())
                    // Windows can acknowledge cancellation only after finishing
                    // some complex paths. Keep a responsive helper warm even
                    // under load, but do not wait the full render deadline.
                    .min(Duration::from_secs(1));
                if pipe.tx.try_send(CommandMessage::Cancel).is_ok()
                    && matches!(pipe.rx.recv_timeout(grace), Ok(Ok(_)))
                {
                    *cache = Some(pipe);
                }
                return Err(reason);
            }
            match pipe.rx.recv_timeout(Duration::from_millis(10)) {
                Ok(Ok(Some(out))) => break out,
                Err(RecvTimeoutError::Timeout) => continue,
                _ => return Err(error()),
            }
        };
        if let Some(Region([_, _, _, _, w, h])) = area
            && out.pixels.dimensions() != (w, h)
        {
            return Err(error());
        }
        *cache = Some(pipe);
        let (w, h) = out.pixels.dimensions();
        let mut image = DecodedImage::new(w, h, out.pixels.into_raw());
        if !overview && area.is_none() {
            image.preview = Some(crate::preview::Info {
                view,
                pages: out.pages,
                triangles: 0,
                embedded: false,
            });
        }
        Ok(image)
    }
}
