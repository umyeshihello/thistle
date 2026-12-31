//! Fonts installed on the system, for characters that the bundled ones lack.

use harfrust::Font;
use memmap2::Mmap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const MAX_FONTS: usize = 100;

pub fn open(path: &Path) -> Option<Font> {
    let file = File::open(path).ok()?;
    // SAFETY: system font files are not modified in place while in use.
    let map: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(unsafe { Mmap::map(&file) }.ok()?);
    Font::new(map, 0)
}

/// Their files, the best ones last.
pub fn find() -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from("/usr/share/fonts"), "/usr/local/share/fonts".into()];
    if let Some(windows) = std::env::var_os("WINDIR") {
        dirs = vec![PathBuf::from(windows).join("Fonts")];
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/fonts"));
    }
    let mut found = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                dirs.push(path);
            } else if let Some(rank) = rank(&entry.file_name().to_string_lossy()) {
                found.push((rank, path));
            }
        }
    }
    found.sort();
    found.truncate(MAX_FONTS);
    found.into_iter().rev().map(|(_, path)| path).collect()
}

/// How early to try a font file, lowest first, or `None` for unsuitable ones.
fn rank(file_name: &str) -> Option<u8> {
    let name = file_name.to_ascii_lowercase();
    let contains = |parts: &[&str]| parts.iter().any(|p| name.contains(p));
    if !contains(&[".ttf", ".otf", ".ttc"]) || contains(&["bold", "italic", "oblique", "light", "thin", "color"]) {
        return None;
    }
    // Fonts covering the most used scripts, on Linux and then on Windows.
    if contains(&["sanscjk", "sansfallback", "wqy", "msyh", "msgothic", "malgun.", "arial.", "seguisym", "nirmala."]) {
        return Some(0);
    }
    Some(if contains(&["notosans", "tahoma.", "leelawui.", "ebrima.", "gadugi."]) { 1 } else { 2 })
}
