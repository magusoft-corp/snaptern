//! `.snaptern` project files: a zip container with `document.json`, the original image
//! and any combined images. Edits stay editable when the project is reopened.

use crate::document::{DocState, Document};
use image::{ImageFormat, RgbaImage};
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, Write};
use std::path::Path;
use std::sync::Arc;
use zip::write::SimpleFileOptions;

pub const PROJECT_EXTENSION: &str = "snaptern";
const FORMAT_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("zip: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("image: {0}")]
    Image(#[from] image::ImageError),
    #[error("unsupported project version {0}")]
    Version(u32),
    #[error("project is missing {0}")]
    Missing(String),
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Manifest {
    version: u32,
    app: String,
    state: DocState,
    images: Vec<u64>,
}

fn png_bytes(img: &RgbaImage) -> Result<Vec<u8>, ProjectError> {
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png)?;
    Ok(buf.into_inner())
}

pub fn write_project<W: Write + Seek>(doc: &Document, writer: W) -> Result<(), ProjectError> {
    let mut zip = zip::ZipWriter::new(writer);
    // PNG is already compressed; store it as-is.
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated =
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let manifest = Manifest {
        version: FORMAT_VERSION,
        app: format!("snaptern {}", env!("CARGO_PKG_VERSION")),
        state: doc.state.clone(),
        images: doc.images.keys().copied().collect(),
    };
    zip.start_file("document.json", deflated)?;
    zip.write_all(&serde_json::to_vec_pretty(&manifest)?)?;
    zip.start_file("original.png", stored)?;
    zip.write_all(&png_bytes(&doc.base)?)?;
    for (id, img) in &doc.images {
        zip.start_file(format!("images/{id}.png"), stored)?;
        zip.write_all(&png_bytes(img)?)?;
    }
    zip.finish()?;
    Ok(())
}

pub fn read_project<R: Read + Seek>(reader: R) -> Result<Document, ProjectError> {
    let mut zip = zip::ZipArchive::new(reader)?;
    let manifest: Manifest = {
        let mut f = zip
            .by_name("document.json")
            .map_err(|_| ProjectError::Missing("document.json".into()))?;
        let mut s = String::new();
        f.read_to_string(&mut s)?;
        serde_json::from_str(&s)?
    };
    if manifest.version > FORMAT_VERSION {
        return Err(ProjectError::Version(manifest.version));
    }
    let mut load = |name: &str| -> Result<RgbaImage, ProjectError> {
        let mut f = zip
            .by_name(name)
            .map_err(|_| ProjectError::Missing(name.into()))?;
        let mut bytes = Vec::with_capacity(f.size() as usize);
        f.read_to_end(&mut bytes)?;
        Ok(image::load_from_memory_with_format(&bytes, ImageFormat::Png)?.into_rgba8())
    };
    let base = load("original.png")?;
    let mut images = BTreeMap::new();
    for id in &manifest.images {
        images.insert(*id, Arc::new(load(&format!("images/{id}.png"))?));
    }
    Ok(Document {
        base: Arc::new(base),
        images,
        state: manifest.state,
    })
}

/// Saves atomically (write to a temp file, then rename).
pub fn save_project(doc: &Document, path: &Path) -> Result<(), ProjectError> {
    let tmp = path.with_extension("snaptern.tmp");
    {
        let file = std::fs::File::create(&tmp)?;
        write_project(doc, std::io::BufWriter::new(file))?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn load_project(path: &Path) -> Result<Document, ProjectError> {
    read_project(std::io::BufReader::new(std::fs::File::open(path)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::{Shape, Style};
    use crate::geom::{Point, Rect};

    #[test]
    fn roundtrip() {
        let mut img = RgbaImage::new(40, 30);
        img.put_pixel(3, 4, image::Rgba([1, 2, 3, 255]));
        let mut doc = Document::new(img);
        doc.add(
            Shape::Rect {
                rect: Rect::new(1.0, 2.0, 3.0, 4.0),
                corner_radius: 2.0,
            },
            Style::default(),
        );
        doc.insert_image(RgbaImage::new(5, 5), Some(Point::new(0.0, 0.0)));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.snaptern");
        save_project(&doc, &path).unwrap();
        let back = load_project(&path).unwrap();
        assert_eq!(back.state, doc.state);
        assert_eq!(*back.base, *doc.base);
        assert_eq!(back.images.len(), 1);
    }
}
