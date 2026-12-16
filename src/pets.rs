use crate::store::Result;
#[cfg(test)]
use focus_anchor_core::petpacks::read_manifest;
pub use focus_anchor_core::petpacks::{Pet, default_pet, discover};
use gtk::gdk_pixbuf::{InterpType, Pixbuf};
use std::path::Path;
pub fn import(source: &Path, destination: &Path) -> Result<Pet> {
    let pet = focus_anchor_core::petpacks::import(source, destination)?;
    Sprite::load(&pet, 72)?;
    Ok(pet)
}
pub struct Sprite {
    pub frames: Vec<Vec<Pixbuf>>,
}
fn visible(pixbuf: &Pixbuf) -> bool {
    if !pixbuf.has_alpha() {
        return true;
    }
    let bytes = pixbuf.read_pixel_bytes();
    let pixels = bytes.as_ref();
    let channels = pixbuf.n_channels() as usize;
    let stride = pixbuf.rowstride() as usize;
    let width = pixbuf.width() as usize;
    (0..pixbuf.height() as usize).any(|y| {
        (0..width).any(|x| {
            pixels
                .get(y * stride + x * channels + channels - 1)
                .is_some_and(|alpha| *alpha > 0)
        })
    })
}
impl Sprite {
    pub fn load(pet: &Pet, height: i32) -> Result<Self> {
        let sheet = Pixbuf::from_file(&pet.image)?;
        let (cw, ch) = (sheet.width() / pet.columns, sheet.height() / pet.rows);
        let height = height.clamp(48, 128);
        let width = (((cw as f64 / ch as f64) * height as f64).round() as i32).clamp(1, 192);
        let mut frames = vec![];
        for row in 0..pet.rows {
            let mut valid = vec![];
            for col in 0..pet.columns {
                let frame = sheet.new_subpixbuf(col * cw, row * ch, cw, ch);
                if visible(&frame) {
                    valid.push(
                        frame
                            .scale_simple(width, height, InterpType::Bilinear)
                            .ok_or("Cannot resize sprite")?,
                    );
                }
            }
            frames.push(valid);
        }
        if frames[0].is_empty() {
            return Err("The package has no visible idle frames".into());
        }
        if pet.claude_layout {
            // Claude Pet: idle, wave, run, failed, review, jump, extra1, extra2.
            // Normalize into the Codex state order used by the native renderer.
            frames = [0, 2, 2, 1, 5, 3, 4, 2, 4]
                .into_iter()
                .map(|row| frames[row].clone())
                .collect();
        }
        Ok(Self { frames })
    }
    pub fn frame_count(&self, row: usize) -> usize {
        self.frames
            .get(row)
            .filter(|frames| !frames.is_empty())
            .unwrap_or(&self.frames[0])
            .len()
    }
    pub fn frame(&self, row: usize, index: usize) -> &Pixbuf {
        let row = self
            .frames
            .get(row)
            .filter(|v| !v.is_empty())
            .unwrap_or(&self.frames[0]);
        &row[index % row.len()]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use gtk::gdk_pixbuf::Colorspace;
    use serde_json::json;
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };
    struct Stage(PathBuf);
    impl Drop for Stage {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    use std::fs::File;
    use std::io::Write;
    fn fixture() -> Stage {
        let dir = Stage(std::env::temp_dir().join(format!(
                "achor-pet-test-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            )));
        fs::create_dir_all(&dir.0).unwrap();
        dir
    }
    fn package(root: &Path) -> PathBuf {
        let mut bytes = vec![0; 8 * 24 * 9 * 26 * 4];
        for row in 0..9 {
            let at = (row * 26 * 8 * 24) * 4;
            bytes[at + 3] = 255;
        }
        let sheet =
            Pixbuf::from_mut_slice(bytes, Colorspace::Rgb, true, 8, 8 * 24, 9 * 26, 8 * 24 * 4);
        sheet.savev(root.join("sprite.png"), "png", &[]).unwrap();
        fs::write(root.join("pet.json"),json!({"id":"test","displayName":"Test","spriteVersionNumber":1,"spritesheetPath":"sprite.png"}).to_string()).unwrap();
        root.join("pet.json")
    }
    #[test]
    fn invisible_frames_are_filtered_and_import_is_independent() {
        let source = fixture();
        let manifest = package(&source.0);
        let pet = read_manifest(&manifest, "Test").unwrap();
        let sprite = Sprite::load(&pet, 72).unwrap();
        assert!(sprite.frames.iter().all(|row| row.len() == 1));
        assert_eq!(sprite.frame(4, 99).height(), 72);
        let dest = fixture();
        let imported = import(&manifest, &dest.0).unwrap();
        fs::remove_dir_all(&source.0).unwrap();
        assert!(Sprite::load(&imported, 72).is_ok());
    }
    #[test]
    fn claude_pack_alias_grid_and_animation_states_survive_import() {
        let source = fixture();
        let mut pixels = vec![0; 9 * 24 * 8 * 26 * 4];
        for row in 0..8 {
            let at = row * 26 * 9 * 24 * 4;
            pixels[at] = (row + 1) as u8 * 20;
            pixels[at + 3] = 255;
        }
        let sheet =
            Pixbuf::from_mut_slice(pixels, Colorspace::Rgb, true, 8, 9 * 24, 8 * 26, 9 * 24 * 4);
        sheet
            .savev(source.0.join("sprite.png"), "png", &[])
            .unwrap();
        fs::write(source.0.join("pet.json"), json!({"name":"Claude fixture","slug":"claude-fixture","spritesheet":"sprite.png","grid":{"cols":9,"rows":8}}).to_string()).unwrap();
        let pet = read_manifest(&source.0.join("pet.json"), "Claude").unwrap();
        assert!(pet.claude_layout);
        let sprite = Sprite::load(&pet, 72).unwrap();
        assert_eq!(sprite.frames.len(), 9);
        assert_eq!(sprite.frames[7][0], sprite.frames[1][0]);
        assert_ne!(sprite.frames[7][0], sprite.frames[0][0]);
        let destination = fixture();
        let imported = import(&source.0, &destination.0).unwrap();
        assert_eq!(imported.columns, 9);
        assert_eq!(imported.rows, 8);
        assert!(imported.claude_layout);
        assert!(Sprite::load(&imported, 72).is_ok());
    }
    #[test]
    fn manifest_path_escape_is_rejected() {
        let source = fixture();
        let outside = fixture();
        let _ = package(&outside.0);
        fs::write(
            source.0.join("pet.json"),
            json!({"spritesheetPath":outside.0.join("sprite.png")}).to_string(),
        )
        .unwrap();
        assert!(read_manifest(&source.0.join("pet.json"), "Test").is_err());
    }
    #[test]
    fn zip_traversal_is_rejected() {
        let source = fixture();
        let archive = source.0.join("bad.zip");
        let mut writer = zip::ZipWriter::new(File::create(&archive).unwrap());
        writer
            .start_file("../escape", zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"invalid").unwrap();
        writer.finish().unwrap();
        let dest = fixture();
        assert!(import(&archive, &dest.0).is_err());
        assert!(fs::read_dir(&dest.0).unwrap().next().is_none());
    }
}
