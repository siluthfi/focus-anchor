type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
const MAX_FILE: u64 = 16 * 1024 * 1024;
#[derive(Clone, Debug, serde::Serialize)]
pub struct Pet {
    pub id: String,
    pub description: String,
    pub version: u32,
    pub manifest: PathBuf,
    pub name: String,
    pub source: String,
    pub image: PathBuf,
    pub rows: i32,
    pub columns: i32,
    pub claude_layout: bool,
}
pub fn read_manifest(path: &Path, source: &str) -> Result<Pet> {
    if fs::metadata(path)?.len() > 16384 {
        return Err("pet.json is too large".into());
    }
    let value: Value = serde_json::from_slice(&fs::read(path)?)?;
    let folder = path.parent().ok_or("Invalid pet folder")?.canonicalize()?;
    let relative = Path::new(
        value["spritesheetPath"]
            .as_str()
            .or_else(|| value["spritesheet"].as_str())
            .ok_or("The pet manifest must specify a spritesheet")?,
    );
    if relative.is_absolute() {
        return Err("The sprite path must stay inside the package".into());
    }
    let image = folder.join(relative).canonicalize()?;
    if !image.starts_with(&folder) || !image.is_file() || fs::metadata(&image)?.len() > MAX_FILE {
        return Err("Invalid or oversized spritesheet".into());
    }
    let version = value["spriteVersionNumber"].as_i64().unwrap_or(1);
    let rows = match version {
        1 => 9,
        2 => 11,
        _ => return Err("Unsupported sprite version; use v1 or v2".into()),
    };
    let size = imagesize::size(&image)?;
    let (width, height) = (
        i32::try_from(size.width).unwrap_or(0),
        i32::try_from(size.height).unwrap_or(0),
    );
    let (columns, rows) = match (value["grid"]["cols"].as_i64(), value["grid"]["rows"].as_i64()) {
        (Some(columns), Some(rows)) => (i32::try_from(columns).unwrap_or(0), i32::try_from(rows).unwrap_or(0)),
        _ if value["spritesheetPath"].is_null() && width % 9 == 0 && height % 8 == 0 => (9, 8),
        _ => (8, rows),
    };
    if !(matches!((columns, rows), (8, 9) | (8, 11) | (9, 8)) || ((columns,rows)==(1,1) && value["kind"]=="static"))
        || !(columns..=4096).contains(&width)
        || !(rows..=4096).contains(&height)
        || width % columns != 0
        || height % rows != 0
    {
        return Err("Use a Codex 8×9 / 8×11 or Claude Pet 9×8 spritesheet grid".into());
    }
    let raw_id = value["id"].as_str().or_else(|| value["slug"].as_str()).unwrap_or("pet");
    let folder_name = folder.file_name().unwrap_or_default().to_string_lossy();
    let id = if source == "Default" {
        "default".into()
    } else if source == "Imported" {
        format!("imported:{folder_name}")
    } else {
        format!("{}:{raw_id}", source.to_lowercase())
    };
    Ok(Pet {
        id,
        description: value["description"].as_str().unwrap_or("").chars().take(300).collect(),
        version: version as u32,
        manifest: path.canonicalize()?,
        name: value["displayName"]
            .as_str()
            .or_else(|| value["name"].as_str())
            .unwrap_or("Pet")
            .chars()
            .take(100)
            .collect(),
        source: source.into(),
        image,
        rows,
        columns,
        claude_layout: columns == 9 && rows == 8,
    })
}
pub fn discover() -> Vec<Pet> {
    let user = crate::paths::home();
    let roots = [
        (crate::paths::data_dir().join("pets"), "Imported"),
        (
            std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| user.join(".codex"))
                .join("pets"),
            "Codex",
        ),
        (
            std::env::var_os("CLAUDE_PET_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| user.join(".claude-pet"))
                .join("pets"),
            "Claude",
        ),
        (user.join(".codepet/pets"), "Claude"),
        (user.join(".claude/pets"), "Claude"),
    ];
    let mut found = default_pet().into_iter().collect::<Vec<_>>();
    let mut seen = HashSet::new();
    for (root, source) in roots {
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten().take(128) {
                if let Ok(pet) = read_manifest(&entry.path().join("pet.json"), source)
                    && seen.insert(pet.manifest.clone())
                {
                    found.push(pet);
                }
            }
        }
    }
    found.sort_by(|a, b| (a.source!="Default").cmp(&(b.source!="Default")).then(a.name.cmp(&b.name)).then(a.source.cmp(&b.source)));
    found
}
struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn manifests(root: &Path, depth: u8, result: &mut Vec<PathBuf>) -> Result<()> {
    if depth > 3 {
        return Ok(());
    }
    for entry in fs::read_dir(root)?.take(128) {
        let entry = entry?;
        if entry.file_type()?.is_symlink() {
            return Err("Pet packages cannot contain symlinks".into());
        }
        let path = entry.path();
        if path.is_dir() {
            manifests(&path, depth + 1, result)?;
        } else if path.file_name().is_some_and(|n| n == "pet.json") {
            result.push(path);
        }
    }
    Ok(())
}
pub fn import(source: &Path, destination: &Path) -> Result<Pet> {
    fs::create_dir_all(destination)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let stage = Stage(destination.join(format!(".import-{}-{stamp}", std::process::id())));
    fs::create_dir(&stage.0)?;
    let manifest = if source.extension().is_some_and(|s| s.eq_ignore_ascii_case("zip")) {
        let mut archive = zip::ZipArchive::new(File::open(source)?)?;
        if archive.len() > 64 {
            return Err("The ZIP contains too many files".into());
        }
        let mut total = 0;
        for i in 0..archive.len() {
            let file = archive.by_index(i)?;
            let relative = file.enclosed_name().ok_or("Unsafe ZIP path")?.to_owned();
            if file.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
                return Err("ZIP symlinks are not supported".into());
            }
            total += file.size();
            if file.size() > MAX_FILE || total > 32 * 1024 * 1024 {
                return Err("The pet package is too large".into());
            }
            let path = stage.0.join("unpacked").join(relative);
            if file.is_dir() {
                fs::create_dir_all(&path)?;
            } else {
                fs::create_dir_all(path.parent().ok_or("Invalid ZIP path")?)?;
                let written = std::io::copy(&mut file.take(MAX_FILE + 1), &mut File::create(&path)?)?;
                if written > MAX_FILE {
                    return Err("The pet file is too large".into());
                }
            }
        }
        let mut found = vec![];
        manifests(&stage.0.join("unpacked"), 0, &mut found)?;
        if found.len() != 1 {
            return Err("Choose a ZIP containing exactly one pet.json".into());
        }
        found.remove(0)
    } else if source.is_dir() {
        source.join("pet.json")
    } else {
        source.to_owned()
    };
    let pet = read_manifest(&manifest, "Imported")?;
    let mut value: Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    let ext = pet
        .image
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| e.len() < 8)
        .unwrap_or("png");
    let file = format!("spritesheet.{ext}");
    fs::copy(&pet.image, stage.0.join(&file))?;
    value["spritesheetPath"] = json!(file);
    value["grid"] = json!({"cols":pet.columns,"rows":pet.rows});
    fs::write(stage.0.join("pet.json"), serde_json::to_vec_pretty(&value)?)?;
    let _ = fs::remove_dir_all(stage.0.join("unpacked"));
    let id = value["id"]
        .as_str()
        .or_else(|| value["slug"].as_str())
        .unwrap_or("pet")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(40)
        .collect::<String>();
    let final_dir = destination.join(format!("{id}-{stamp}"));
    fs::rename(&stage.0, &final_dir)?;
    read_manifest(&final_dir.join("pet.json"), "Imported")
}

/// The default is offered in the picker; an existing selection is never replaced.
pub fn default_pet() -> Result<Pet> {
    let root = crate::paths::data_dir().join("builtins/anchor-v1");
    fs::create_dir_all(&root)?;
    let image = root.join("spritesheet.png");
    let manifest = root.join("pet.json");
    if !image.exists() {
        fs::write(&image, include_bytes!("../../icons/64x64.png"))?;
    }
    if !manifest.exists() {
        fs::write(
            &manifest,
            json!({"id":"default","name":"Anchor","kind":"static","spritesheet":"spritesheet.png","grid":{"cols":1,"rows":1}})
                .to_string(),
        )?;
    }
    read_manifest(&manifest, "Default")
}

pub fn discover_in(root: &Path, source: &str) -> Vec<Pet> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .take(128)
        .filter_map(|entry| read_manifest(&entry.path().join("pet.json"), source).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn package(root: &Path) {
        fs::write(
            root.join("spritesheet.png"),
            include_bytes!("../tests/fixtures/claude-pet.png"),
        )
        .unwrap();
        fs::write(root.join("pet.json"),json!({"name":"Claude fixture","slug":"fixture","spritesheet":"spritesheet.png","grid":{"cols":9,"rows":8}}).to_string()).unwrap();
    }
    #[test]
    fn claude_package_import_preserves_grid_and_is_independent() {
        let source = tempfile::tempdir().unwrap();
        package(source.path());
        let destination = tempfile::tempdir().unwrap();
        let pet = import(source.path(), destination.path()).unwrap();
        source.close().unwrap();
        assert!(pet.claude_layout);
        assert_eq!((pet.columns, pet.rows), (9, 8));
        assert!(read_manifest(&pet.manifest, "Imported").is_ok());
    }
    #[test]
    fn image_path_must_stay_inside_the_package() {
        let source = tempfile::tempdir().unwrap();
        package(source.path());
        let outside = tempfile::tempdir().unwrap();
        package(outside.path());
        fs::write(
            source.path().join("pet.json"),
            json!({"spritesheet":outside.path().join("spritesheet.png")}).to_string(),
        )
        .unwrap();
        assert!(read_manifest(&source.path().join("pet.json"), "Claude").is_err());
    }
    #[test]
    fn zip_import_rejects_parent_paths() {
        use std::io::Write;
        let source = tempfile::tempdir().unwrap();
        let archive = source.path().join("bad.zip");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file("../escape.png", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"x").unwrap();
        zip.finish().unwrap();
        assert!(import(&archive, &source.path().join("library")).is_err());
        assert!(!source.path().join("escape.png").exists());
    }
}
