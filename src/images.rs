//! The images of a page.
//!
//! Each address is stored once, however often it is used. Files are loaded
//! when they come near the visible part of the page, and only those in or next
//! to it are kept as pixels.

mod inline_svg;
mod player;
mod source;

use crate::dom::{Document, NodeId};
use crate::image::{Bitmap, Image};
use crate::net::{Kind, Request};
use crate::style::{Styles, Window};
use crate::url::{Url, decode_data_url, is_data_url};
pub use inline_svg::view_box_ratio;
pub use player::FrameJob;
use player::Player;
use std::collections::HashMap;
use std::sync::Arc;

/// How many bytes of files a page keeps before it drops those that are far away.
const MAX_FILES: usize = 16 << 20;

pub type ImageId = u32;

pub struct Images {
    /// What addresses are relative to.
    base: Url,
    entries: Vec<Entry>,
    /// Entries by address, or by the source of an inline SVG image.
    by_source: HashMap<Arc<str>, ImageId>,
    /// What was chosen for `<img>` elements. `None` if they have no source.
    by_node: HashMap<NodeId, Option<ImageId>>,
    /// Elements that inline SVG images can refer to, once needed.
    shapes: Option<HashMap<String, NodeId>>,
    last_player: u32,
}

/// What has to be done in the background for an image.
pub enum Work {
    /// Decodes it to a size.
    Decode(Image, (u32, u32)),
    Frame(FrameJob),
}

struct Entry {
    /// `None` for images that are part of the page itself.
    url: Option<Url>,
    state: State,
    /// In CSS pixels. Stays known when the file is dropped.
    size: Option<(f32, f32)>,
    /// Set if a layout had to guess the ratio of width to height, or could not
    /// even do that.
    guess: Option<Option<f32>>,
    bitmap: Option<Bitmap>,
    /// The size it is being decoded to in the background.
    decoding: Option<(u32, u32)>,
    /// For animations that are visible, or were a moment ago.
    player: Option<Player>,
}

enum State {
    New,
    Loading,
    Ready(Image),
    Failed,
}

impl Images {
    pub fn new(base: Url) -> Images {
        Images {
            base,
            entries: Vec::new(),
            by_source: HashMap::new(),
            by_node: HashMap::new(),
            shapes: None,
            last_player: 0,
        }
    }

    /// The image of an `<img>` element. `None` if there is nothing to show
    /// except its description.
    pub fn for_element(&mut self, doc: &Document, id: NodeId, window: Window) -> Option<ImageId> {
        let known = self.by_node.get(&id).copied();
        let image = known.unwrap_or_else(|| {
            let image = source::choose(doc, id, window).and_then(|url| self.for_url(&url));
            // Numbers of generated nodes are used again for others.
            if !doc.is_generated(id) {
                self.by_node.insert(id, image);
            }
            image
        })?;
        (!matches!(self.entries[image as usize].state, State::Failed)).then_some(image)
    }

    pub fn for_url(&mut self, source: &str) -> Option<ImageId> {
        if let Some(id) = self.by_source.get(source) {
            return Some(*id);
        }
        if is_data_url(source) {
            let image = decode_data_url(source).and_then(|data| Image::new(data.into()));
            return Some(self.add(source.into(), None, image.map_or(State::Failed, State::Ready)));
        }
        let mut url = self.base.join(source).ok()?;
        if self.base.scheme == "https" && url.scheme == "http" {
            // W3C Mixed Content section 4.1.
            url.scheme = "https".into();
        }
        let address = Arc::<str>::from(url.to_string());
        let known = self.by_source.get(&address).copied();
        let id = known.unwrap_or_else(|| self.add(address, Some(url), State::New));
        self.by_source.insert(source.into(), id);
        Some(id)
    }

    /// The image of an `<svg>` element, for a size in device pixels.
    pub fn for_svg(&mut self, doc: &Document, styles: &Styles, id: NodeId, size: (f32, f32)) -> ImageId {
        let shapes = self.shapes.get_or_insert_with(|| inline_svg::find_shapes(doc));
        let source = inline_svg::serialize(doc, styles, shapes, id, size);
        if let Some(id) = self.by_source.get(&*source) {
            return *id;
        }
        let source = Arc::<str>::from(source);
        let image = Image::new(source.clone().into());
        self.add(source, None, image.map_or(State::Failed, State::Ready))
    }

    fn add(&mut self, source: Arc<str>, url: Option<Url>, state: State) -> ImageId {
        let size = if let State::Ready(image) = &state { Some((image.width, image.height)) } else { None };
        self.entries.push(Entry { url, state, size, guess: None, bitmap: None, decoding: None, player: None });
        let id = self.entries.len() as ImageId - 1;
        self.by_source.insert(source, id);
        id
    }

    /// Uses an image that was loaded along with the page.
    pub fn add_loaded(&mut self, url: Url, image: Image) {
        self.add(url.to_string().into(), Some(url), State::Ready(image));
    }

    /// The size in CSS pixels, once it is known.
    pub fn size(&self, id: ImageId) -> Option<(f32, f32)> {
        self.entries[id as usize].size
    }

    /// Tells that a layout depends on the size, which is not known yet.
    pub fn guess(&mut self, id: ImageId, ratio: Option<f32>) {
        self.entries[id as usize].guess = Some(ratio);
    }

    /// Whether the layout can change once the image is there.
    pub fn is_unsized(&self, id: ImageId) -> bool {
        self.entries[id as usize].size.is_none() && self.entries[id as usize].guess == Some(None)
    }

    pub fn is_new(&self, id: ImageId) -> bool {
        matches!(self.entries[id as usize].state, State::New)
    }

    /// The request for an image, which counts as loading from now on.
    pub fn start_loading(&mut self, id: ImageId) -> Option<Request> {
        let entry = &mut self.entries[id as usize];
        let url = entry.url.clone().filter(|_| matches!(entry.state, State::New))?;
        entry.state = State::Loading;
        Some(Request { kind: Kind::Image, ..Request::get(url) })
    }

    /// Takes in an image that has arrived. Returns whether the page needs a
    /// new layout.
    pub fn loaded(&mut self, id: ImageId, image: Option<Image>) -> bool {
        let entry = &mut self.entries[id as usize];
        let Some(image) = image else {
            entry.state = State::Failed;
            return true; // Its description needs a place.
        };
        let size = (image.width, image.height);
        entry.state = State::Ready(image);
        if entry.size.replace(size) == Some(size) {
            return false;
        }
        let ratio = size.0 / size.1;
        // Attributes are often rounded.
        entry.guess.is_some_and(|guess| guess.is_none_or(|guess| (guess / ratio - 1.0).abs() > 0.02))
    }

    /// What to do for showing an image in a size in device pixels, unless that
    /// has been done or is on its way.
    pub fn start_decoding(&mut self, id: ImageId, (width, height): (f32, f32), is_visible: bool) -> Option<Work> {
        let entry = &mut self.entries[id as usize];
        let State::Ready(image) = &entry.state else { return None };
        let size = image.best_size(width, height);
        if let Some(player) = &mut entry.player {
            player.size = size; // For the frames from now on.
            return None;
        }
        if is_visible && image.is_animated() {
            entry.decoding = None;
            return self.play(id, size).map(Work::Frame);
        }
        let is_done = entry.bitmap.as_ref().is_some_and(|b| (b.width, b.height) == size);
        if is_done || entry.decoding == Some(size) {
            return None;
        }
        entry.decoding = Some(size);
        Some(Work::Decode(image.clone(), size))
    }

    /// Takes in a decoded image. Returns whether the page needs a new layout.
    pub fn decoded(&mut self, id: ImageId, size: (u32, u32), bitmap: Option<Bitmap>) -> bool {
        let entry = &mut self.entries[id as usize];
        if entry.decoding != Some(size) {
            return false; // No longer needed, or not at this size.
        }
        entry.decoding = None;
        if bitmap.is_none() {
            entry.state = State::Failed;
        }
        entry.bitmap = bitmap;
        entry.bitmap.is_none()
    }

    pub fn bitmap(&self, id: ImageId) -> Option<&Bitmap> {
        self.entries[id as usize].bitmap.as_ref()
    }

    /// Drops the pixels of all images that `keep` does not accept.
    pub fn retain_bitmaps(&mut self, keep: impl Fn(ImageId) -> bool) {
        for (id, entry) in (0..).zip(&mut self.entries) {
            if !keep(id) {
                (entry.bitmap, entry.decoding, entry.player) = (None, None, None);
            }
        }
    }

    /// Drops the files of images that are `far` away, if the page has a lot of
    /// them. They are loaded again when they come closer, mostly from the cache.
    pub fn limit_files(&mut self, far: impl Fn(ImageId) -> bool) {
        let size = |entry: &Entry| match &entry.state {
            State::Ready(image) if entry.url.is_some() => image.bytes(),
            _ => 0,
        };
        let mut total: usize = self.entries.iter().map(size).sum();
        for (id, entry) in (0..).zip(&mut self.entries) {
            if total <= MAX_FILES {
                break;
            }
            let size = size(entry);
            if size > 0 && far(id) {
                total -= size;
                entry.state = State::New;
            }
        }
    }

    /// Keeps only what cannot be loaded again, while the page is not shown.
    pub fn sleep(&mut self) {
        self.retain_bitmaps(|_| false);
        for entry in self.entries.iter_mut().filter(|e| e.url.is_some()) {
            if !matches!(entry.state, State::Failed) {
                entry.state = State::New;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::parse;

    const WINDOW: Window = Window { width: 1000.0, height: 500.0, scale: 1.0 };

    fn images() -> Images {
        Images::new(Url::parse("https://a.example/dir/page").unwrap())
    }

    #[test]
    fn addresses() {
        let mut images = images();
        let doc = parse("<img src=x.png><img src='../dir/x.png'><img src='http://b/y'><img><img src='data:,no'>");
        let nodes: Vec<_> = doc.descendants(0).filter(|n| doc.tag(*n) == "img").collect();
        let found: Vec<_> = nodes.iter().map(|n| images.for_element(&doc, *n, WINDOW)).collect();
        assert_eq!(found, [Some(0), Some(0), Some(1), None, None]);
        assert_eq!(images.start_loading(0).unwrap().url.to_string(), "https://a.example/dir/x.png");
        assert!(images.start_loading(0).is_none(), "already loading");
        assert_eq!(images.start_loading(1).unwrap().url.to_string(), "https://b/y");
    }

    #[test]
    fn life_of_an_image() {
        let mut images = images();
        let id = images.for_url("x").unwrap();
        images.guess(id, None);
        assert!(images.is_unsized(id) && images.start_loading(id).is_some());
        let image = Image::new(b"<svg xmlns='http://www.w3.org/2000/svg' width='20' height='10'/>"[..].into()).unwrap();
        assert!(images.loaded(id, Some(image.clone())));
        let Some(Work::Decode(file, size)) = images.start_decoding(id, (40.0, 20.0), true) else { panic!() };
        assert!(images.start_decoding(id, (40.0, 20.0), true).is_none());
        assert!(!images.decoded(id, (1, 1), None), "of an earlier size");
        assert!(!images.decoded(id, size, file.decode(size)));
        assert_eq!(images.bitmap(id).unwrap().width, 40);
        images.sleep();
        assert!(images.bitmap(id).is_none() && images.is_new(id));
        assert_eq!(images.size(id), Some((20.0, 10.0)));
        images.start_loading(id);
        assert!(!images.loaded(id, Some(image)), "the size was known");
    }

    #[test]
    fn forgets_files() {
        let mut images = images();
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/><!--{}-->",
            "x".repeat(MAX_FILES / 3)
        );
        let image = Image::new(svg.into_bytes().into()).unwrap();
        for i in 0..5 {
            let id = images.for_url(&i.to_string()).unwrap();
            images.start_loading(id);
            images.loaded(id, Some(image.clone()));
        }
        images.limit_files(|id| id != 0);
        let is_new: Vec<_> = (0..5).map(|id| images.is_new(id)).collect();
        assert_eq!(is_new, [false, true, true, true, false], "no more than necessary");
        assert_eq!(images.size(1), Some((9.0, 9.0)));
    }
}
