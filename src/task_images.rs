use focus_anchor_core::attachments::{MAX_IMAGES, TaskImage};
use gtk::{
    gdk_pixbuf::{InterpType, Pixbuf, PixbufLoader},
    prelude::*,
};
use std::{cell::RefCell, rc::Rc};

type RedrawOwner = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

pub struct ImagePicker {
    pub widget: gtk::Box,
    pub images: Rc<RefCell<Vec<TaskImage>>>,
    _redraw_owner: RedrawOwner,
}
fn preview(image: &TaskImage, width: i32, height: i32) -> Option<Pixbuf> {
    let loader = PixbufLoader::new();
    loader.write(&image.bytes).ok()?;
    loader.close().ok()?;
    let source = loader.pixbuf()?;
    let scale = (width as f64 / source.width() as f64)
        .min(height as f64 / source.height() as f64)
        .min(1.0);
    source.scale_simple(
        (source.width() as f64 * scale).round().max(1.0) as i32,
        (source.height() as f64 * scale).round().max(1.0) as i32,
        InterpType::Bilinear,
    )
}
impl ImagePicker {
    pub fn new(parent: &gtk::Dialog, notes: &gtk::TextView, initial: Vec<TaskImage>) -> Self {
        Self::build(parent, notes, initial, false)
    }
    fn build(
        parent: &gtk::Dialog,
        notes: &gtk::TextView,
        initial: Vec<TaskImage>,
        readonly: bool,
    ) -> Self {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 6);
        widget.style_context().add_class("notes-media");
        let error = gtk::Label::new(None);
        error.set_xalign(0.0);
        error.set_line_wrap(true);
        error.set_no_show_all(true);
        error.style_context().add_class("form-error");
        widget.pack_start(&error, false, false, 0);
        let rows = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let scroller = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
        scroller.set_min_content_height(84);
        scroller.set_no_show_all(true);
        scroller.add(&rows);
        widget.pack_start(&scroller, false, false, 0);
        let images = Rc::new(RefCell::new(initial));
        let redraw_owner = Rc::new(RefCell::new(None::<Rc<dyn Fn()>>));
        let redraw: Rc<dyn Fn()> = {
            let rows = rows.downgrade();
            let scroller = scroller.downgrade();
            let parent = parent.downgrade();
            let images = images.clone();
            let weak = Rc::downgrade(&redraw_owner);
            Rc::new(move || {
                let Some(rows) = rows.upgrade() else { return };
                for child in rows.children() {
                    rows.remove(&child);
                }
                for (index, image) in images.borrow().iter().enumerate() {
                    let tile = gtk::Box::new(gtk::Orientation::Vertical, 3);
                    let open = gtk::Button::new();
                    open.style_context().add_class("fa-btn-ghost");
                    open.set_tooltip_text(Some(&format!("View {}", image.name)));
                    open.add(&gtk::Image::from_pixbuf(preview(image, 72, 48).as_ref()));
                    let images_open = images.clone();
                    let parent = parent.clone();
                    open.connect_clicked(move |_| {
                        let Some(selected) = images_open.borrow().get(index).cloned() else {
                            return;
                        };
                        let Some(parent) = parent.upgrade() else {
                            return;
                        };
                        let dialog = gtk::Dialog::with_buttons(
                            Some(&selected.name),
                            Some(&parent),
                            gtk::DialogFlags::MODAL,
                            &[("Close", gtk::ResponseType::Close)],
                        );
                        dialog.content_area().add(&gtk::Image::from_pixbuf(
                            preview(&selected, 720, 480).as_ref(),
                        ));
                        dialog.show_all();
                        dialog.run();
                        dialog.close();
                    });
                    tile.pack_start(&open, false, false, 0);
                    let remove = gtk::Button::with_label("Remove");
                    remove.style_context().add_class("fa-btn-ghost");
                    remove.set_tooltip_text(Some(&image.name));
                    let images = images.clone();
                    let weak = weak.clone();
                    remove.connect_clicked(move |_| {
                        images.borrow_mut().remove(index);
                        if let Some(owner) = weak.upgrade()
                            && let Some(redraw) = owner.borrow().as_ref()
                        {
                            redraw();
                        }
                    });
                    if !readonly {
                        tile.pack_start(&remove, false, false, 0);
                    }
                    rows.pack_start(&tile, false, false, 0);
                }
                rows.show_all();
                if let Some(scroller) = scroller.upgrade() {
                    scroller.set_visible(!images.borrow().is_empty());
                }
            })
        };
        *redraw_owner.borrow_mut() = Some(redraw.clone());
        let images_paste = images.clone();
        let redraw_paste = redraw.clone();
        let paste_error = error.clone();
        let paste_image: Rc<dyn Fn() -> bool> = Rc::new(move || {
            let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
            let Some(image) = clipboard.wait_for_image() else {
                return false;
            };
            let result = (|| -> Result<(), String> {
                if images_paste.borrow().len() >= MAX_IMAGES {
                    return Err("A task can have up to 6 images.".into());
                }
                if image.width() as u64 * image.height() as u64 > 40_000_000 {
                    return Err("Image is too large.".into());
                }
                let image = TaskImage::new(
                    "Pasted image.png",
                    image
                        .save_to_bufferv("png", &[])
                        .map_err(|e| e.to_string())?,
                )?;
                images_paste.borrow_mut().push(image);
                Ok(())
            })();
            match result {
                Ok(()) => paste_error.hide(),
                Err(message) => {
                    paste_error.set_text(&message);
                    paste_error.show();
                }
            }
            redraw_paste();
            true
        });
        notes.connect_paste_clipboard(move |notes| {
            if readonly {
                return;
            }
            if paste_image() {
                notes.stop_signal_emission_by_name("paste-clipboard");
            }
        });
        redraw();
        Self {
            widget,
            images,
            _redraw_owner: redraw_owner,
        }
    }
}
