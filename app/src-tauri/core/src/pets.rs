//! The cross-platform package catalog used by the Tauri desktop.
use serde::Serialize;
use std::path::{Path, PathBuf};
pub const ATLAS_COLS: u32 = 8;
pub const ATLAS_ROWS_V1: u32 = 9;
pub const ATLAS_ROWS_V2: u32 = 11;
pub const STATES: [&str; 9] = [
    "idle",
    "running-right",
    "running-left",
    "waving",
    "jumping",
    "failed",
    "waiting",
    "running",
    "review",
];
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PetPackage {
    pub id: String,
    pub display_name: String,
    pub description: String,
    pub spritesheet_path: PathBuf,
    pub manifest_path: PathBuf,
    pub sprite_version: u32,
    pub source: String,
    pub columns: i32,
    pub rows: i32,
    pub claude_layout: bool,
}
pub fn discover_pets(base: Option<&Path>) -> Vec<PetPackage> {
    let pets = match base {
        Some(path) => crate::petpacks::discover_in(path, "Codex"),
        None => crate::petpacks::discover(),
    };
    pets.into_iter()
        .map(|p| PetPackage {
            id: p.id,
            display_name: p.name,
            description: p.description,
            spritesheet_path: p.image,
            manifest_path: p.manifest,
            sprite_version: p.version,
            source: p.source,
            columns: p.columns,
            rows: p.rows,
            claude_layout: p.claude_layout,
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_valid_packages_and_preserves_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("blob");
        std::fs::create_dir_all(&good).unwrap();
        std::fs::write(good.join("pet.json"),r#"{"id":"blob","displayName":"Blob","spriteVersionNumber":2,"spritesheetPath":"spritesheet.png","grid":{"cols":9,"rows":8}}"#).unwrap();
        std::fs::write(
            good.join("spritesheet.png"),
            include_bytes!("../tests/fixtures/claude-pet.png"),
        )
        .unwrap();
        let broken = dir.path().join("broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("pet.json"), "{}").unwrap();
        let pets = discover_pets(Some(dir.path()));
        assert_eq!(pets.len(), 1);
        assert_eq!(pets[0].display_name, "Blob");
        assert_eq!(pets[0].sprite_version, 2);
        assert!(pets[0].claude_layout);
    }
}
