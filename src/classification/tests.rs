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

use super::*;

#[test]
fn explicit_transfer_never_deletes_the_source_or_alias_on_overwrite() {
    let temp = Scratch::new();
    let (_, _, source) = temp.sample();
    let dir = temp.0.join("target");
    fs::create_dir(&dir).unwrap();
    let dst = dir.join(source.file_name().unwrap());
    fs::hard_link(&source, &dst).unwrap();
    for moving in [false, true] {
        for folder in [&temp.0, &dir] {
            assert!(transfer_to(&source, folder, moving, true).is_err());
            assert_eq!(fs::read(&source).unwrap(), b"sample");
            assert_eq!(fs::read(&dst).unwrap(), b"sample");
        }
    }
}
#[test]
fn explicit_transfer_replaces_only_on_success() {
    let temp = Scratch::new();
    let (_, _, source) = temp.sample();
    let dir = temp.0.join("target");
    fs::create_dir(&dir).unwrap();
    let dest = dir.join(source.file_name().unwrap());
    fs::write(&dest, b"old").unwrap();
    for moving in [false, true] {
        assert!(transfer_to(&source, &dir, moving, false).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        let other = temp.0.join("renamed");
        fs::rename(&source, &other).unwrap();
        assert!(transfer_to(&source, &dir, moving, true).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        fs::rename(other, &source).unwrap();
    }
    transfer_to(&source, &dir, false, true).unwrap();
    assert!(source.exists());
    assert_eq!(fs::read(&dest).unwrap(), b"sample");
    fs::write(&source, b"new").unwrap();
    transfer_to(&source, &dir, true, true).unwrap();
    assert!(!source.exists());
    assert_eq!(fs::read(&dest).unwrap(), b"new");
}

pub(crate) struct Scratch(pub PathBuf);
impl Scratch {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "siv-sort-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn sample(&self) -> (Catalog, PathBuf, PathBuf) {
        let image = self.0.join("测试, photo.jpg");
        fs::write(&image, b"sample").unwrap();
        (Catalog::default(), self.0.join("categories.json"), image)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn copy_collision_preserves_both_files_and_undo_is_scoped() {
    let dir = Scratch::new();
    let (mut db, file, src) = dir.sample();
    let target = dir.0.join("results");
    db.options.labels[0].folder = target.clone();
    fs::create_dir(&target).unwrap();
    let occupied = target.join(src.file_name().unwrap());
    fs::write(&occupied, b"old").unwrap();
    let undo = db.classify(&file, &dir.0, &src, 1, false, None).unwrap();
    let created = undo.destination().unwrap();
    assert_eq!(created, target.join("测试, photo (2).jpg"));
    assert_eq!(fs::read(created).unwrap(), b"sample");
    assert!(db.classify(&file, &dir.0, &src, 1, false, None).is_err());
    assert_eq!(db.images.len(), 1);
    db.undo(&file, &undo).unwrap();
    assert_eq!(fs::read(&occupied).unwrap(), b"old");
    assert!(!created.exists());
    assert_eq!(fs::read(&src).unwrap(), b"sample");
    assert!(Catalog::read(&file).unwrap().images.is_empty());
}

#[test]
fn copy_undo_protects_edited_output_and_missing_source() {
    let dir = Scratch::new();
    let (mut db, file, src) = dir.sample();
    let undo = db.classify(&file, &dir.0, &src, 2, false, None).unwrap();
    let output = undo.destination().unwrap();
    fs::write(output, b"edited").unwrap();
    assert!(db.undo(&file, &undo).is_err());
    assert_eq!(fs::read(output).unwrap(), b"edited");
    fs::write(output, b"sample").unwrap();
    fs::remove_file(&src).unwrap();
    assert!(db.undo(&file, &undo).is_err());
    assert!(output.exists());
    assert_eq!(Catalog::read(&file).unwrap().images.len(), 1);
}

#[test]
fn move_undo_never_replaces_a_new_original() {
    let dir = Scratch::new();
    let (mut db, file, src) = dir.sample();
    db.options.mode = Mode::Move;
    let change = db.classify(&file, &dir.0, &src, 1, false, None).unwrap();
    let dest = change.destination().unwrap();
    assert!(!src.exists());
    assert!(Catalog::read(&file).unwrap().images.contains_key(dest));
    fs::write(&src, b"new").unwrap();
    assert!(db.undo(&file, &change).is_err());
    assert_eq!(fs::read(&src).unwrap(), b"new");
    assert_eq!(fs::read(dest).unwrap(), b"sample");
    fs::remove_file(&src).unwrap();
    db.undo(&file, &change).unwrap();
    assert!(!dest.exists());
    assert_eq!(fs::read(&src).unwrap(), b"sample");
}

#[test]
fn multiple_tags_resume_export_and_remove_without_touching_pixels() {
    let dir = Scratch::new();
    let (mut db, file, src) = dir.sample();
    let next = dir.0.join("next.png");
    db.options.mode = Mode::Tag;
    db.options.labels[0].name = "=test,1".into();
    db.classify(&file, &dir.0, &src, 1, false, Some(src.clone()))
        .unwrap();
    let second = db
        .classify(&file, &dir.0, &src, 3, false, Some(next.clone()))
        .unwrap();
    let mut db = Catalog::read(&file).unwrap();
    assert_eq!(db.resume[&dir.0], next);
    assert_eq!(db.images[&src].labels.len(), 2);
    let csv = dir.0.join("labels.csv");
    assert_eq!(db.export(&csv, &dir.0).unwrap(), 2);
    assert!(db.export(&csv, &dir.0).is_err());
    let s = fs::read_to_string(csv).unwrap();
    assert!(s.contains("\"'=test,1\""));
    assert_eq!(s.lines().count(), 3);
    assert!(s.starts_with('\u{feff}'));
    let removed = db.classify(&file, &dir.0, &src, 1, true, None).unwrap();
    assert_eq!(db.images[&src].labels[0].id, 3);
    db.undo(&file, &removed).unwrap();
    db.undo(&file, &second).unwrap();
    assert_eq!(db.images[&src].labels[0].id, 1);
    assert!(!dir.0.join("Classified").exists());
    assert_eq!(fs::read(&src).unwrap(), b"sample");
}

#[test]
fn failed_save_and_same_folder_leave_the_original_untouched() {
    let dir = Scratch::new();
    let (mut db, _, src) = dir.sample();
    db.options.mode = Mode::Move;
    let invalid = dir.0.join("missing/db.json");
    assert!(db.classify(&invalid, &dir.0, &src, 1, false, None).is_err());
    assert!(db.images.is_empty());
    assert!(
        !db.options
            .target(&dir.0, &db.options.labels[0])
            .join(src.file_name().unwrap())
            .exists()
    );
    db.options.labels[0].folder = dir.0.clone();
    assert!(db.classify(&invalid, &dir.0, &src, 1, false, None).is_err());
    assert_eq!(fs::read(&src).unwrap(), b"sample");
}

#[test]
fn aliased_paths_cannot_remove_the_only_copy() {
    let dir = Scratch::new();
    let (_, _, src) = dir.sample();
    let digest = transfer(&mut File::open(&src).unwrap(), io::sink()).unwrap();
    assert!(
        remove_duplicate(
            &src,
            &dir.0.join(".").join(src.file_name().unwrap()),
            digest
        )
        .is_err()
    );
    assert_eq!(fs::read(src).unwrap(), b"sample");
}

#[test]
fn invalid_config_and_ambiguous_category_names_are_rejected() {
    let dir = Scratch::new();
    let (mut db, file, _) = dir.sample();
    fs::write(&file, b"{oops").unwrap();
    assert!(Catalog::read(&file).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"{oops");
    assert!(db.options.validate().is_ok());
    db.options.labels[1].key = "1".to_string();
    assert!(db.options.validate().is_err());
    db.options.labels[1].key.clear();
    db.options.labels[0].name = "..".into();
    assert!(db.options.validate().is_err());
}
#[test]
fn same_length_replacement_invalidates_tag_and_undo() {
    let dir = Scratch::new();
    let (mut db, file, src) = dir.sample();
    db.options.mode = Mode::Tag;
    let change = db.classify(&file, &dir.0, &src, 1, false, None).unwrap();
    fs::write(&src, b"SAMPLE").unwrap();
    assert!(db.undo(&file, &change).is_err());
    let db = Catalog::read(&file).unwrap();
    assert!(db.images.is_empty());
    assert_eq!(db.archived.len(), 1);
}
#[test]
fn legacy_record_without_digest_uses_existing_copy() {
    let dir = Scratch::new();
    let (mut db, file, src) = dir.sample();
    db.classify(&file, &dir.0, &src, 1, false, None).unwrap();
    let mut old = serde_json::to_value(db).unwrap();
    old["images"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .next()
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("fingerprint");
    fs::write(&file, serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(Catalog::read(&file).unwrap().images.len(), 1);
    fs::write(&src, b"SAMPLE").unwrap();
    assert!(Catalog::read(&file).unwrap().images.is_empty());
}
