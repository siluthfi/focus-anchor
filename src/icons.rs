use gtk::gdk_pixbuf::{InterpType, Pixbuf};
use std::{collections::HashMap, io::Cursor};
thread_local! {
    static SOURCES: HashMap<&'static str, Pixbuf> = [
        ("BB", include_bytes!("../app/src/assets/providers/bb.png").as_slice()),
        ("Codex", include_bytes!("../app/src/assets/providers/codex.webp").as_slice()),
        ("Claude", include_bytes!("../app/src/assets/providers/claude.png").as_slice()),
    ].into_iter().filter_map(|(name, bytes)| {
        Pixbuf::from_read(Cursor::new(bytes)).ok()
            .and_then(|p| p.scale_simple(16,16,InterpType::Bilinear))
            .map(|p| (name,p))
    }).collect();
}
pub fn source(name: &str) -> gtk::Image {
    SOURCES.with(|sources| gtk::Image::from_pixbuf(sources.get(name)))
}
pub fn available() -> bool {
    SOURCES.with(|sources| sources.len() == 3)
}
