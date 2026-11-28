//! Image viewer mode: the list of images an editor window can step through
//! (the files that were opened, or the images next to a single opened file).

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

/// Extensions the viewer steps through (GIFs show their first frame).
pub const IMAGE_EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff"];

pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// "Natural" file name order: case-insensitive, digit runs compared by value
/// (`img2.png` before `img10.png`).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    natural_cmp_folded(a, b).then_with(|| a.cmp(b))
}

fn natural_cmp_folded(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (na, nb) = (take(&mut a), take(&mut b));
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let ord = ta
                    .len()
                    .cmp(&tb.len())
                    .then_with(|| ta.cmp(tb))
                    .then_with(|| na.len().cmp(&nb.len()));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a.next();
                b.next();
            }
        }
    }
}

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn sort_paths(paths: &mut [PathBuf]) {
    paths.sort_by(|a, b| natural_cmp(&name_of(a), &name_of(b)));
}

/// Images in the folder of `path` in natural order, and the index of `path` among them.
pub fn siblings(path: &Path) -> (Vec<PathBuf>, usize) {
    let only = || (vec![path.to_path_buf()], 0);
    let Some(dir) = path.parent() else {
        return only();
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return only();
    };
    let mut list: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file() || t.is_symlink()))
        .map(|e| e.path())
        .filter(|p| is_image(p) && !name_of(p).starts_with('.'))
        .collect();
    let name = name_of(path);
    if !list.iter().any(|p| name_of(p) == name) {
        list.push(path.to_path_buf());
    }
    sort_paths(&mut list);
    let index = list.iter().position(|p| name_of(p) == name).unwrap_or(0);
    // Keep the exact path the user opened (relative or not) for the current entry.
    list[index] = path.to_path_buf();
    (list, index)
}

/// The images an editor window steps through.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Gallery {
    pub paths: Vec<PathBuf>,
    pub index: usize,
}

impl Gallery {
    pub fn new(paths: Vec<PathBuf>, index: usize) -> Self {
        let index = index.min(paths.len().saturating_sub(1));
        Self { paths, index }
    }

    pub fn len(&self) -> usize {
        self.paths.len()
    }

    pub fn current(&self) -> Option<&Path> {
        self.paths.get(self.index).map(PathBuf::as_path)
    }

    /// Index `delta` steps away, wrapping around like Windows Photos.
    pub fn step(&self, delta: i32) -> Option<usize> {
        let n = self.paths.len() as i64;
        if n < 2 {
            return None;
        }
        Some((self.index as i64 + delta as i64).rem_euclid(n) as usize)
    }

    /// Drops an entry that could not be opened; returns false when nothing is left.
    pub fn remove(&mut self, index: usize) -> bool {
        if index < self.paths.len() {
            self.paths.remove(index);
            if self.index > index || self.index >= self.paths.len() {
                self.index = self.index.saturating_sub(1);
            }
        }
        !self.paths.is_empty()
    }

    pub fn position_text(&self) -> String {
        if self.paths.len() < 2 {
            String::new()
        } else {
            format!("{} / {}", self.index + 1, self.paths.len())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut names = vec![
            "img10.png",
            "IMG2.png",
            "img1.png",
            "a.png",
            "img02.png",
            "Zebra.png",
            "b.jpg",
        ];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            vec![
                "a.png",
                "b.jpg",
                "img1.png",
                "IMG2.png",
                "img02.png",
                "img10.png",
                "Zebra.png"
            ]
        );
    }

    #[test]
    fn recognizes_image_extensions() {
        assert!(is_image(Path::new("a/b.PNG")));
        assert!(is_image(Path::new("x.tiff")));
        assert!(!is_image(Path::new("x.mp4")));
        assert!(!is_image(Path::new("x.snaptern")));
        assert!(!is_image(Path::new("noext")));
    }

    #[test]
    fn lists_sibling_images() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "shot10.png",
            "shot2.jpg",
            "notes.txt",
            "clip.mp4",
            "shot1.webp",
            ".hidden.png",
        ] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        std::fs::create_dir(dir.path().join("folder.png")).unwrap();
        let (list, index) = siblings(&dir.path().join("shot2.jpg"));
        let names: Vec<String> = list.iter().map(|p| name_of(p)).collect();
        assert_eq!(names, vec!["shot1.webp", "shot2.jpg", "shot10.png"]);
        assert_eq!(index, 1);
    }

    #[test]
    fn stepping_wraps_and_removal_keeps_position() {
        let mut g = Gallery::new(["a", "b", "c"].iter().map(PathBuf::from).collect(), 2);
        assert_eq!(g.position_text(), "3 / 3");
        assert_eq!(g.step(1), Some(0));
        assert_eq!(g.step(-1), Some(1));
        assert!(g.remove(2));
        assert_eq!(g.index, 1);
        assert_eq!(g.current(), Some(Path::new("b")));
        assert!(g.remove(0));
        assert_eq!(g.current(), Some(Path::new("b")));
        assert_eq!(g.step(1), None);
        assert_eq!(g.position_text(), "");
    }
}
