//! The user's own pictures as backgrounds: copied into the project, so that
//! it does not depend on where they were.

use std::path::Path;

use br_core::ErrorCode;
use br_project::BundlePath;

use crate::error::AppError;

const FOLDER: &str = "assets";
/// Larger files are refused before they are read.
const MAX_BYTES: u64 = 60 * 1024 * 1024;
/// Width of the sample the page shows.
const SAMPLE_WIDTH: u32 = 480;

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> AppError + '_ {
    move |e| AppError::new(ErrorCode::Io, format!("{}: {e}", path.display()))
}

/// Copies the picture at `from` into the bundle at `root`; its path there.
pub fn import(from: &Path, root: &Path) -> Result<String, AppError> {
    let size = std::fs::metadata(from).map_err(io(from))?.len();
    if size > MAX_BYTES {
        return Err(AppError::new(
            ErrorCode::Unsupported,
            "the picture is larger than 60 MB",
        ));
    }
    let bytes = std::fs::read(from).map_err(io(from))?;
    br_render::wallpapers::check(&bytes)
        .map_err(|_| AppError::new(ErrorCode::Unsupported, "only JPEG and PNG pictures can be used"))?;
    let extension = if bytes.starts_with(b"\x89PNG") { "png" } else { "jpg" };
    let folder = root.join(FOLDER);
    std::fs::create_dir_all(&folder).map_err(io(&folder))?;
    let name = format!("{FOLDER}/background-{}.{extension}", br_project::ItemId::new());
    let to = root.join(&name);
    std::fs::write(&to, bytes).map_err(io(&to))?;
    Ok(name)
}

/// A small copy of a picture of the bundle at `root`, as a `data:` URL.
pub fn sample(root: &Path, path: &str) -> Result<String, AppError> {
    let path = BundlePath::new(path).map_err(|e| AppError::new(ErrorCode::InvalidData, e.to_string()))?;
    let png = br_render::wallpapers::sample(&root.join(path.as_str()), SAMPLE_WIDTH)?;
    Ok(format!("data:image/png;base64,{}", crate::thumbnail::base64(&png)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_copied_into_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let (from, root) = (dir.path().join("mine.png"), dir.path().join("a.brec"));
        std::fs::create_dir(&root).unwrap();
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, 40, 20);
        encoder.set_color(png::ColorType::Rgb);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&[90; 40 * 20 * 3])
            .unwrap();
        std::fs::write(&from, file).unwrap();
        let name = import(&from, &root).unwrap();
        assert!(root.join(&name).is_file());
        assert!(sample(&root, &name).unwrap().starts_with("data:image/png;base64,"));
        sample(&root, "../mine.png").unwrap_err();
        std::fs::write(&from, b"not a picture").unwrap();
        assert_eq!(import(&from, &root).unwrap_err().code, ErrorCode::Unsupported.as_str());
    }
}
