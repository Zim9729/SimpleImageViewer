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

//! A photo has one physical location and any number of labels. Only operations
//! performed by this process are undoable. Never take deletion authority from
//! the portable JSON file.
use rust_i18n::t;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    #[default]
    Copy,
    Move,
    Tag,
}

impl Mode {
    pub fn name(self) -> String {
        match self {
            Self::Copy => t!("sort.copy"),
            Self::Move => t!("sort.move"),
            Self::Tag => t!("sort.tag"),
        }
        .to_string()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Label {
    pub id: u64,
    pub name: String,
    pub color: [u8; 3],
    pub key: String,
    /// Optional override. Blank uses the label name under the common root.
    pub folder: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Options {
    pub labels: Vec<Label>,
    pub root: PathBuf,
    pub mode: Mode,
    pub advance: bool,
}

impl Default for Options {
    fn default() -> Self {
        let labels = [
            (t!("sort.normal"), [44, 181, 133]),
            (t!("sort.issue"), [237, 99, 100]),
            (t!("sort.review"), [228, 170, 48]),
            (t!("sort.blur"), [68, 149, 240]),
            (t!("sort.other"), [166, 121, 231]),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (name, color))| Label {
            id: i as u64 + 1,
            name: name.to_string(),
            color,
            key: (i + 1).to_string(),
            folder: PathBuf::new(),
        })
        .collect();
        Self {
            labels,
            root: PathBuf::new(),
            mode: Mode::Copy,
            advance: true,
        }
    }
}

impl Options {
    pub fn label(&self, id: u64) -> Option<&Label> {
        self.labels.iter().find(|l| l.id == id)
    }

    pub fn base(&self, album: &Path) -> PathBuf {
        if self.root.as_os_str().is_empty() {
            album.join("Classified")
        } else {
            self.root.clone()
        }
    }

    pub fn target(&self, album: &Path, label: &Label) -> PathBuf {
        if label.folder.as_os_str().is_empty() {
            self.base(album).join(&label.name)
        } else {
            label.folder.clone()
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        let mut keys = HashSet::new();
        if self.labels.is_empty() {
            return Err(t!("sort.invalid_name").to_string());
        }
        for l in &self.labels {
            if !ids.insert(l.id)
                || l.name.trim().is_empty()
                || l.name.ends_with(['.', ' '])
                || l.name
                    .chars()
                    .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
                || !names.insert(l.name.to_lowercase())
            {
                return Err(t!("sort.invalid_name").to_string());
            }
            if !l.key.is_empty() && !keys.insert(l.key.to_ascii_lowercase()) {
                return Err(t!("sort.conflict", key = &l.key).to_string());
            }
        }
        for dir in self.labels.iter().map(|l| &l.folder).chain([&self.root]) {
            if !dir.as_os_str().is_empty() && !dir.is_absolute() {
                return Err(t!("sort.absolute").to_string());
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Mark {
    pub id: u64,
    pub mode: Mode,
    pub output: Option<PathBuf>,
    #[serde(default)]
    pub output_stamp: Option<Stamp>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entry {
    #[serde(default)]
    pub fingerprint: Option<u64>,
    #[serde(default)]
    pub stamp: Option<Stamp>,
    pub original: PathBuf,
    pub album: PathBuf,
    pub labels: Vec<Mark>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Catalog {
    pub options: Options,
    /// Always keyed by the location of the original, including after a move.
    pub images: BTreeMap<PathBuf, Entry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archived: Vec<Entry>,
    pub resume: BTreeMap<PathBuf, PathBuf>,
}

#[derive(Clone, Debug)]
pub(crate) struct Undo {
    pub source: PathBuf,
    pub album: PathBuf,
    before: Option<Entry>,
    after: Option<Entry>,
    created: Option<Output>,
    pub moved: bool,
}

impl Undo {
    pub fn uses(&self, id: u64) -> bool {
        self.before
            .iter()
            .chain(self.after.iter())
            .any(|e| e.labels.iter().any(|m| m.id == id))
    }
    pub fn destination(&self) -> Option<&Path> {
        self.created.as_ref().map(|o| o.path.as_path())
    }
}

#[derive(Clone, Debug)]
struct Output {
    path: PathBuf,
    fingerprint: u64,
}

// Hash the bytes as we copy. Use fixed blocks so short reads do not change
// the undo guard. This distinguishes same-size edits even with coarse mtimes.
fn transfer(input: &mut File, mut out: impl Write) -> io::Result<u64> {
    use std::hash::Hasher;
    let len = input.metadata()?.len();
    // Persist a fixed algorithm across Rust upgrades.
    let mut digest = siphasher::sip::SipHasher13::new();
    let mut bytes = vec![0; 128 * 1024];
    let mut remaining = len;
    while remaining > 0 {
        let chunk = &mut bytes[..remaining.min(128 * 1024) as usize];
        input.read_exact(chunk)?;
        digest.write(chunk);
        out.write_all(chunk)?;
        remaining -= chunk.len() as u64;
    }
    if input.metadata()?.len() != len {
        return Err(io::Error::other(t!("sort.changed").to_string()));
    }
    Ok(digest.finish())
}

fn regular(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.file_type().is_file() {
        return Err(t!("sort.changed").to_string());
    }
    Ok(())
}

fn unchanged(path: &Path, fingerprint: u64) -> Result<(), String> {
    regular(path)?;
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    if transfer(&mut file, io::sink()).map_err(|e| e.to_string())? != fingerprint {
        return Err(t!("sort.changed").to_string());
    }
    Ok(())
}

// Before a move, undo or rollback removes either path, check that the
// other copy still exists and the two paths have not become aliases.
fn remove_duplicate(remove: &Path, keep: &Path, fingerprint: u64) -> Result<(), String> {
    let canonical = |p: &Path| fs::canonicalize(p).map_err(|e| e.to_string());
    if canonical(remove)? == canonical(keep)?
        || same_file::is_same_file(remove, keep).map_err(|e| e.to_string())?
    {
        return Err(t!("sort.changed").to_string());
    }
    unchanged(keep, fingerprint)?;
    unchanged(remove, fingerprint)?;
    fs::remove_file(remove).map_err(|e| e.to_string())
}

fn create_copy(source: &Path, desired: &Path, suffix: bool) -> Result<Output, String> {
    regular(source)?;
    let parent = desired
        .parent()
        .ok_or_else(|| t!("sort.absolute").to_string())?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    if desired == source
        || (source.file_name() == desired.file_name()
            && fs::canonicalize(source.parent().unwrap_or(Path::new("."))).ok()
                == fs::canonicalize(parent).ok())
    {
        return Err(t!("sort.same").to_string());
    }
    let mut input = File::open(source).map_err(|e| e.to_string())?;
    let mut path = desired.to_owned();
    for n in 2..=10001 {
        let mut file = match File::create_new(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && suffix => {
                let mut name = desired.file_stem().unwrap_or_default().to_owned();
                name.push(format!(" ({n})"));
                if let Some(ext) = desired.extension() {
                    name.push(".");
                    name.push(ext);
                }
                path = parent.join(name);
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                return Err(t!("sort.occupied").to_string());
            }
            Err(e) => return Err(e.to_string()),
        };
        let result = transfer(&mut input, &mut file).and_then(|digest| {
            if let Ok(modified) = input.metadata()?.modified() {
                let _ = file.set_modified(modified);
            }
            file.sync_all()?;
            Ok(digest)
        });
        drop(file);
        match result {
            Ok(fingerprint) => return Ok(Output { path, fingerprint }),
            Err(e) => {
                let _ = fs::remove_file(&path);
                return Err(e.to_string());
            }
        }
    }
    Err(t!("sort.occupied").to_string())
}

// Keep the prior destination until a complete replacement can be published.
// A no-replace commit must also reject files created after the initial check.
fn publish_file(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    if replace {
        return fs::rename(from, to);
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide = |p: &Path| -> io::Result<Vec<u16>> {
            let mut name: Vec<_> = p.as_os_str().encode_wide().collect();
            if name.contains(&0) {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            name.push(0);
            Ok(name)
        };
        let (from, to) = (wide(from)?, wide(to)?);
        // SAFETY: both buffers are NUL terminated and remain alive for the call.
        if unsafe { winapi::um::winbase::MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::hard_link(from, to)?;
        fs::remove_file(from)
    }
}

pub(crate) fn transfer_to(
    source: &Path,
    folder: &Path,
    moving: bool,
    overwrite: bool,
) -> Result<(), crate::app::FileOpError> {
    use crate::app::FileOpError as E;
    let failure = |e: String| {
        if moving {
            E::MoveFailed(e)
        } else {
            E::CopyFailed(e)
        }
    };
    regular(source).map_err(|_| E::InvalidSource)?;
    let dest = folder.join(source.file_name().ok_or(E::InvalidSource)?);
    fs::create_dir_all(folder).map_err(|e| E::CreateDirFailed(e.to_string()))?;
    let replace = match fs::symlink_metadata(&dest) {
        Ok(meta) => {
            if !overwrite
                || !meta.file_type().is_file()
                || same_file::is_same_file(source, &dest).map_err(|e| failure(e.to_string()))?
            {
                return Err(E::TargetFileExists);
            }
            true
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(failure(e.to_string())),
    };
    let map_error = |e: io::Error| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            E::TargetFileExists
        } else {
            failure(e.to_string())
        }
    };
    if moving {
        match publish_file(source, &dest, replace) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
            Err(e) => return Err(map_error(e)),
        }
    }
    let temp = folder.join(format!(".siv-{:032x}.tmp", rand::random::<u128>()));
    let staged = create_copy(source, &temp, false).map_err(failure)?;
    let commit = unchanged(&temp, staged.fingerprint)
        .and_then(|_| unchanged(source, staged.fingerprint))
        .map_err(failure)
        .and_then(|_| publish_file(&temp, &dest, replace).map_err(map_error));
    if let Err(err) = commit {
        let _ = remove_duplicate(&temp, source, staged.fingerprint);
        return Err(err);
    }
    if moving {
        remove_duplicate(source, &dest, staged.fingerprint).map_err(E::RemoveSourceFailed)?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    len: u64,
    modified: std::time::SystemTime,
    created: std::time::SystemTime,
}
fn stamp(path: &Path) -> Option<Stamp> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    Some(Stamp {
        len: meta.len(),
        modified: meta.modified().ok()?,
        created: meta.created().ok()?,
    })
}
// A metadata match avoids reading entire large galleries during background indexing.
// All actual mutations still verify the bytes, including on coarse timestamp filesystems.
fn matches_stamp(path: &Path, saved: &Option<Stamp>) -> bool {
    saved
        .as_ref()
        .is_some_and(|old| old.len >= 65536 && stamp(path).as_ref() == Some(old))
}
fn fingerprint(path: &Path) -> Result<u64, String> {
    regular(path)?;
    File::open(path)
        .and_then(|mut f| transfer(&mut f, io::sink()))
        .map_err(|e| e.to_string())
}
impl Catalog {
    // A path can be reused. Preserve superseded records separately so that they
    // can neither hide a new original nor authorize deleting an old output.
    fn reconcile(&mut self, path: &Path, digest: u64, fast: bool) {
        let Some(entry) = self.images.get_mut(path) else {
            return;
        };
        let replaced = entry.fingerprint.is_some_and(|old| old != digest);
        let mut stale = Vec::new();
        entry.labels.retain(|m| {
            let keep = !replaced
                && (m.mode != Mode::Copy
                    || m.output.as_ref().is_some_and(|p| {
                        (fast && matches_stamp(p, &m.output_stamp)) || unchanged(p, digest).is_ok()
                    }));
            if !keep {
                stale.push(m.clone());
            }
            keep
        });
        if !stale.is_empty() {
            self.archived.push(Entry {
                labels: stale,
                ..entry.clone()
            });
        }
        entry.fingerprint = Some(digest);
        if entry.labels.is_empty() {
            self.images.remove(path);
        }
    }
    pub fn verify_records(&mut self) {
        for path in self.images.keys().cloned().collect::<Vec<_>>() {
            // Offline originals are retained. Only reclassify after a successful read.
            let entry = &self.images[&path];
            let cached = entry
                .fingerprint
                .filter(|_| matches_stamp(&path, &entry.stamp));
            if let Some(hash) = cached.or_else(|| fingerprint(&path).ok()) {
                self.reconcile(&path, hash, true);
            }
        }
    }

    pub fn read(file: &Path) -> Result<Self, String> {
        let data = match fs::read(file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.to_string()),
        };
        let mut catalog: Self = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
        catalog.options.validate()?;
        catalog.verify_records();
        Ok(catalog)
    }

    pub fn save(&self, file: &Path) -> Result<(), String> {
        let tmp = file.with_extension(format!("{}.tmp", rand::random::<u64>()));
        let f = File::create_new(&tmp).map_err(|e| e.to_string())?;
        let result = (|| -> io::Result<()> {
            let mut writer = BufWriter::new(f);
            serde_json::to_writer(&mut writer, self)?;
            writer.flush()?;
            writer.get_ref().sync_all()?;
            drop(writer);
            fs::rename(&tmp, file)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result.map_err(|e| e.to_string())
    }

    fn put(&mut self, path: &Path, entry: Option<Entry>) {
        if let Some(entry) = entry {
            self.images.insert(path.to_owned(), entry);
        } else {
            self.images.remove(path);
        }
    }

    pub fn classify(
        &mut self,
        file: &Path,
        album: &Path,
        source: &Path,
        id: u64,
        detach: bool,
        next: Option<PathBuf>,
    ) -> Result<Undo, String> {
        let digest = fingerprint(source)?;
        self.reconcile(source, digest, false);
        let before = self.images.get(source).cloned();
        let mut entry = before.clone().unwrap_or_else(|| Entry {
            album: album.to_owned(),
            original: source.to_owned(),
            fingerprint: Some(digest),
            stamp: stamp(source),
            labels: Vec::new(),
        });
        let label = self
            .options
            .label(id)
            .ok_or_else(|| t!("sort.invalid_name").to_string())?;
        let mut created = None;
        let moved = !detach && self.options.mode == Mode::Move;
        if detach {
            entry.labels.retain(|l| l.id != id);
            if Some(&entry) == before.as_ref() || before.is_none() {
                return Err(t!("sort.changed").to_string());
            }
        } else {
            if entry.labels.iter().any(|m| m.id == id) {
                return Err(t!("sort.already").to_string());
            }
            if self.options.mode != Mode::Tag {
                let name = source
                    .file_name()
                    .ok_or_else(|| t!("sort.changed").to_string())?;
                let dest = self.options.target(album, label).join(name);
                let out = create_copy(source, &dest, true)?;
                if out.fingerprint != digest {
                    let _ = remove_duplicate(&out.path, source, out.fingerprint);
                    return Err(t!("sort.changed").to_string());
                }
                created = Some(out);
            }
            if moved {
                entry.labels.retain(|m| m.mode != Mode::Move);
            }
            entry.labels.push(Mark {
                id,
                mode: self.options.mode,
                output: created.as_ref().map(|f| f.path.clone()),
                output_stamp: created.as_ref().and_then(|f| stamp(&f.path)),
            });
        }
        entry.stamp = stamp(
            created
                .as_ref()
                .filter(|_| moved)
                .map_or(source, |f| f.path.as_path()),
        );
        let after = (!entry.labels.is_empty()).then_some(entry);
        let change = Undo {
            source: source.to_owned(),
            album: album.to_owned(),
            before,
            after,
            created,
            moved,
        };
        let dest = change.destination().filter(|_| moved).unwrap_or(source);
        if let Some(out) = &change.created
            && moved
            && self.images.contains_key(dest)
        {
            let _ = remove_duplicate(dest, source, out.fingerprint);
            return Err(t!("sort.occupied").to_string());
        }
        let old_cursor = self.resume.get(album).cloned();
        if let Some(path) = next {
            self.resume.insert(album.to_owned(), path);
        }
        let result = (|| {
            if moved {
                self.images.remove(source);
            }
            self.put(dest, change.after.clone());
            self.save(file)?;
            if let Some(out) = &change.created
                && moved
            {
                // Record the new location durably before releasing the source.
                remove_duplicate(source, &out.path, out.fingerprint)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            if moved {
                self.images.remove(dest);
            }
            self.put(source, change.before.clone());
            self.resume.remove(album);
            if let Some(p) = old_cursor {
                self.resume.insert(album.to_owned(), p);
            }
            if let Some(out) = &change.created {
                if moved {
                    let _ = self.save(file);
                }
                let _ = remove_duplicate(&out.path, source, out.fingerprint);
            }
            return Err(error);
        }
        Ok(change)
    }

    pub fn undo(&mut self, file: &Path, change: &Undo) -> Result<(), String> {
        let source = &change.source;
        let current = change
            .destination()
            .filter(|_| change.moved)
            .unwrap_or(source);
        if let Some(hash) = change
            .after
            .as_ref()
            .or(change.before.as_ref())
            .and_then(|e| e.fingerprint)
        {
            unchanged(current, hash)?;
        }
        if self.images.get(current) != change.after.as_ref() {
            return Err(t!("sort.changed").to_string());
        }
        if let Some(out) = &change.created {
            unchanged(&out.path, out.fingerprint)?;
            if change.moved {
                if self.images.contains_key(source) {
                    return Err(t!("sort.occupied").to_string());
                }
                create_copy(&out.path, source, false)?;
            }
            unchanged(source, out.fingerprint)?;
        }
        let old = self.resume.insert(change.album.clone(), source.clone());
        self.images.remove(current);
        self.put(source, change.before.clone());
        let result = self.save(file).and_then(|()| {
            if let Some(out) = &change.created {
                remove_duplicate(&out.path, source, out.fingerprint)?;
            }
            Ok(())
        });
        if let Err(err) = result {
            self.images.remove(source);
            self.put(current, change.after.clone());
            self.resume.remove(&change.album);
            if let Some(old) = old {
                self.resume.insert(change.album.clone(), old);
            }
            let _ = self.save(file);
            if change.moved
                && let Some(out) = &change.created
            {
                let _ = remove_duplicate(source, current, out.fingerprint);
            }
            return Err(err);
        }
        Ok(())
    }

    /// One row per image/label pair. Include the original, current and exported
    /// paths independently, so a moved file or a collision suffix can be found.
    pub fn export(&self, path: &Path, album: &Path) -> Result<usize, String> {
        fn cell(value: &str) -> String {
            let guard = if value.trim_start().starts_with(['=', '+', '-', '@'])
                || value.starts_with(['\r', '\n', '\t'])
            {
                "'"
            } else {
                ""
            };
            format!("\"{guard}{}\"", value.replace('"', "\"\""))
        }
        let f = File::create_new(path).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                t!("sort.occupied").to_string()
            } else {
                e.to_string()
            }
        })?;
        let result = (|| -> io::Result<usize> {
            let mut out = BufWriter::new(f);
            write!(out, "\u{feff}original,current,label,mode,destination\r\n")?;
            let mut count = 0;
            for (current, entry) in &self.images {
                if entry.album != album {
                    continue;
                }
                for mark in &entry.labels {
                    let Some(label) = self.options.label(mark.id) else {
                        continue;
                    };
                    let dest = mark.output.as_deref().unwrap_or(Path::new(""));
                    let mode = match mark.mode {
                        Mode::Copy => "copy",
                        Mode::Move => "move",
                        Mode::Tag => "tag",
                    };
                    write!(
                        out,
                        "{},{},{},{},{}\r\n",
                        cell(&entry.original.to_string_lossy()),
                        cell(&current.to_string_lossy()),
                        cell(&label.name),
                        mode,
                        cell(&dest.to_string_lossy())
                    )?;
                    count += 1;
                }
            }
            out.flush()?;
            out.get_ref().sync_all()?;
            Ok(count)
        })();
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        result.map_err(|e| e.to_string())
    }
}

#[cfg(test)]
pub(crate) mod tests;
