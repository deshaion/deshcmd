mod audio;
mod image_access;
mod interactive;
pub(crate) use image_access::Directories;
mod pages;
pub(crate) mod plugins;

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use audio::Audio;
use deshcmd_engine::{
    self as engine, ArchiveSource, Entry, Kind, Preview, Tab,
    read_pool::{Cancellation, ReadPool},
};
use deshcmd_viewer_host::native::{AudioInfo, Block, BlockKind, DocumentStyle, Snapshot};
use eframe::egui::{self, ColorImage, TextureHandle, vec2};
use pages::{PageImage, Pages};
use plugins::Provider;

pub(crate) const QUICK_PIXELS: u32 = 720;
pub(crate) const GALLERY_PIXELS: u32 = 176;
const PREVIEW_CACHE_CAPACITY: usize = 150;
const DISPLAY_CACHE_BYTES: usize = 64 * 1024 * 1024;
const LOOKAHEAD: usize = 4;
const LOOKBEHIND: usize = 2;
const NEARBY_ROWS: usize = 48;
const MIN_PRELOAD_ROWS: usize = 32;
const MAX_PRELOAD_ROWS: usize = 64;
const WARM_CACHE_BYTES: usize = 16 * 1024 * 1024;
const SPECULATIVE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq, Hash)]
enum Revision {
    Local(Option<SystemTime>, u64),
    Archive(u64),
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Key {
    path: PathBuf,
    revision: Revision,
    pixels: u32,
    plugin_generation: Option<u64>,
    plugin_refresh: u64,
}

impl Key {
    fn new(entry: &Entry, pixels: u32) -> Self {
        Self {
            path: entry.path.clone(),
            revision: entry
                .archive
                .as_ref()
                .map_or(Revision::Local(entry.modified, entry.size), |archive| {
                    Revision::Archive(archive.revision)
                }),
            pixels,
            plugin_generation: None,
            plugin_refresh: 0,
        }
    }
}

#[derive(Clone)]
pub(crate) struct DocumentImage {
    pub(crate) block: usize,
    pub(crate) texture: TextureHandle,
}

pub(crate) enum CachedPreview {
    Image {
        texture: TextureHandle,
        size: egui::Vec2,
        original_size: Option<[u32; 2]>,
    },
    Text(String),
    Document(Vec<Block>, Vec<DocumentImage>, Option<Box<DocumentStyle>>),
    Interactive(Arc<interactive::Frame>),
    Page(PageImage),
    Audio(AudioInfo),
    None,
}

type Decode = dyn Fn(&Key, Kind, Option<&ArchiveSource>, &Cancellation) -> Preview + Send + Sync;
enum Payload {
    Builtin(Preview, String),
    Plugin(Snapshot, Vec<DecodedDocumentImage>),
}

struct DecodedDocumentImage {
    block: usize,
    size: [usize; 2],
    rgba: Vec<u8>,
}

type Pool = ReadPool<u64, Option<Payload>>;

pub(crate) struct Previews {
    pub(crate) image_directories: Directories,
    image_access: image_access::ImageAccess,
    ctx: egui::Context,
    decoder: Arc<Decode>,
    // Keep focused requests independent of speculative decodes and Gallery thumbnails.
    focus_pool: Pool,
    providers: HashMap<String, (u64, Arc<Provider>)>,
    plugin_refresh: u64,
    plugin_generation: u64,
    prediction_pool: Pool,
    gallery_pool: Pool,
    focus: Option<Key>,
    interactive: interactive::Interactive,
    pages: Pages,
    audio: Audio,
    quick_tab: Option<u64>,
    focus_pending: bool,
    focus_loading_since: Option<Instant>,
    focus_completed_load: Option<Instant>,
    warm_pending: HashMap<Key, u64>,
    warm_rejected: HashSet<Key>,
    page_done: HashSet<Key>,
    disk_enabled: bool,
    warm_cache: VecDeque<(Key, Payload)>,
    warm_bytes: usize,
    prefetch: bool,
    last_focus: Option<(u64, PathBuf)>,
    backwards: bool,
    gallery_pending: HashMap<Key, u64>,
    gallery_visible: HashSet<u64>,
    gallery_ready: Option<(u64, Payload)>,
    next_id: u64,
    pub(super) cached: HashMap<Key, CachedPreview>,
    order: VecDeque<(Key, usize)>,
    cached_bytes: usize,
    notices: HashMap<Key, String>,
}

impl Previews {
    pub(crate) fn new(ctx: egui::Context, cache_directory: Option<PathBuf>) -> Self {
        let disk = cache_directory
            .filter(|_| std::env::var_os("DESHCMD_DISABLE_PREVIEW_DISK_CACHE").is_none())
            .map(engine::PreviewDiskCache::new);
        let disk_enabled = disk.is_some();
        let mut previews = Self::with_decoder(
            ctx,
            Arc::new(move |key, kind, archive, cancel| {
                if let Some(archive) = archive {
                    return key
                        .path
                        .strip_prefix(&archive.file)
                        .map_or(Preview::Unavailable, |member| {
                            archive.preview_cancellable(member, kind, key.pixels, cancel)
                        });
                }
                if kind == Kind::Image
                    && key.pixels == QUICK_PIXELS
                    && let Some(disk) = &disk
                {
                    return disk.preview(&key.path, key.pixels, cancel);
                }
                engine::preview_cancellable(&key.path, kind, key.pixels, cancel)
            }),
        );
        previews.disk_enabled = disk_enabled;
        previews
    }

    fn with_decoder(ctx: egui::Context, decoder: Arc<Decode>) -> Self {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new({
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        });
        Self {
            ctx,
            decoder,
            image_directories: Default::default(),
            image_access: Default::default(),
            providers: HashMap::new(),
            plugin_generation: 0,
            plugin_refresh: 0,
            focus_pool: Pool::new(1, 1, wake.clone()),
            prediction_pool: Pool::new(
                2,
                MAX_PRELOAD_ROWS + 1 + LOOKAHEAD + LOOKBEHIND,
                wake.clone(),
            ),
            gallery_pool: Pool::new(1, 32, wake),
            focus: None,
            interactive: interactive::Interactive::default(),
            pages: Pages::default(),
            audio: Audio::default(),
            quick_tab: None,
            focus_pending: false,
            focus_loading_since: None,
            focus_completed_load: None,
            warm_pending: HashMap::new(),
            warm_rejected: HashSet::new(),
            page_done: HashSet::new(),
            disk_enabled: false,
            warm_cache: VecDeque::new(),
            warm_bytes: 0,
            prefetch: std::env::var_os("DESHCMD_DISABLE_PREVIEW_PREFETCH").is_none(),
            last_focus: None,
            backwards: false,
            gallery_pending: HashMap::new(),
            gallery_visible: HashSet::new(),
            gallery_ready: None,
            next_id: 0,
            cached: HashMap::new(),
            order: VecDeque::new(),
            cached_bytes: 0,
            notices: HashMap::new(),
        }
    }

    pub(crate) fn set_providers(&mut self, providers: HashMap<String, Arc<Provider>>) {
        let previous = std::mem::take(&mut self.providers);
        self.providers = providers
            .into_iter()
            .map(|(extension, provider)| {
                let registered = previous
                    .get(&extension)
                    .filter(|(_, old)| {
                        Arc::ptr_eq(old, &provider)
                            || old
                                .identity
                                .as_ref()
                                .is_some_and(|id| provider.identity.as_ref() == Some(id))
                    })
                    .cloned()
                    .unwrap_or_else(|| {
                        self.plugin_generation += 1;
                        (self.plugin_generation, provider)
                    });
                (extension, registered)
            })
            .collect();
        let active: HashSet<_> = self
            .providers
            .values()
            .map(|(generation, _)| *generation)
            .collect();
        self.retain_plugin_previews(|key| {
            key.plugin_generation
                .is_none_or(|generation| active.contains(&generation))
        });
    }

    pub(crate) fn refresh_plugins(&mut self) {
        self.plugin_refresh += 1;
        self.retain_plugin_previews(|key| key.plugin_generation.is_none());
    }

    fn retain_plugin_previews(&mut self, keep: impl Fn(&Key) -> bool) {
        self.order.retain(|(key, bytes)| {
            if !keep(key) {
                self.cached_bytes -= *bytes;
                self.cached.remove(key);
                self.notices.remove(key);
                false
            } else {
                true
            }
        });
        self.warm_cache.retain(|(key, payload)| {
            if !keep(key) {
                self.warm_bytes -= payload_bytes(payload);
                false
            } else {
                true
            }
        });
        if self.focus.as_ref().is_some_and(|key| !keep(key)) {
            self.pages.clear(&self.ctx);
            self.interactive.clear(&self.ctx);
            self.audio.clear(&self.ctx);
            self.focus_pool.retain(|_| false);
        }
        self.warm_pending.retain(|key, _| keep(key));
        self.warm_rejected.retain(keep);
        self.prediction_pool
            .retain(|id| self.warm_pending.values().any(|&wanted| id == wanted));
    }

    fn registered_provider(&self, entry: &Entry) -> Option<&(u64, Arc<Provider>)> {
        if entry.archive.is_some() || entry.is_dir() {
            return None;
        }
        self.providers.get(&entry.extension)
    }

    fn provider(&self, entry: &Entry) -> Option<&Arc<Provider>> {
        self.registered_provider(entry)
            .map(|(_, provider)| provider)
    }

    fn quick_key(&self, entry: &Entry) -> Key {
        let mut key = Key::new(entry, QUICK_PIXELS);
        if let Some((generation, _)) = self.registered_provider(entry) {
            key.plugin_generation = Some(*generation);
            key.plugin_refresh = self.plugin_refresh;
        }
        key
    }

    fn nearby(&self, entry: &Entry, open: bool) -> bool {
        if let Some(provider) = self.provider(entry) {
            return (provider.nearby)() && entry.modified.is_some();
        }
        entry.kind == Kind::Image || open && matches!(entry.kind, Kind::Text | Kind::Code)
    }

    pub(crate) fn focus_plugin_generation(&self) -> Option<u64> {
        self.focus.as_ref()?.plugin_generation
    }

    pub(crate) fn focus_notice(&self) -> Option<&str> {
        self.notices.get(self.focus.as_ref()?).map(String::as_str)
    }

    pub(crate) fn update(&mut self, tab: &Tab, open: bool, page: Option<Range<usize>>) {
        let quick_tab = open.then_some(tab.id);
        if self.quick_tab != quick_tab {
            self.image_access.clear();
            self.pages.clear(&self.ctx);
            self.interactive.clear(&self.ctx);
            self.audio.clear(&self.ctx);
            self.quick_tab = quick_tab;
        }
        let focused = tab.current();
        let mut neighbors = Vec::new();
        if let (Some(position), Some(entry)) = (tab.cursor_position(), focused) {
            match &self.last_focus {
                Some((id, old)) if *id == tab.id => {
                    if let Some(previous) = tab.visible_position(old)
                        && previous != position
                    {
                        self.backwards = position < previous;
                    }
                }
                _ => self.backwards = false,
            }
            if self.prefetch {
                let previewable = |entry: &&Entry| self.nearby(entry, open);
                let forward = (position + 1..tab.visible_count())
                    .take(NEARBY_ROWS)
                    .filter_map(|i| tab.visible_entry(i))
                    .filter(previewable);
                let backward = (0..position)
                    .rev()
                    .take(NEARBY_ROWS)
                    .filter_map(|i| tab.visible_entry(i))
                    .filter(previewable);
                if self.backwards {
                    neighbors.extend(backward.take(LOOKAHEAD));
                    neighbors.extend(forward.take(LOOKBEHIND));
                } else {
                    neighbors.extend(forward.take(LOOKAHEAD));
                    neighbors.extend(backward.take(LOOKBEHIND));
                }
            }
            if self
                .last_focus
                .as_ref()
                .is_none_or(|(id, path)| *id != tab.id || *path != entry.path)
            {
                self.last_focus = Some((tab.id, entry.path.clone()));
            }
        } else {
            self.last_focus = None;
        }
        let page: Vec<_> = page
            .filter(|_| self.prefetch && self.disk_enabled)
            .into_iter()
            .flat_map(|rows| {
                let count = rows.len().clamp(MIN_PRELOAD_ROWS, MAX_PRELOAD_ROWS);
                rows.start..rows.start.saturating_add(count).min(tab.visible_count())
            })
            .filter_map(|index| tab.visible_entry(index))
            .filter(|entry| entry.kind == Kind::Image && entry.archive.is_none())
            .collect();
        self.update_quick(
            focused.filter(|entry| !entry.is_dir()),
            &neighbors,
            open,
            &page,
        );
        self.poll_gallery();
    }

    fn poll_gallery(&mut self) {
        self.gallery_ready = self
            .gallery_pool
            .drain()
            .pop()
            .and_then(|(id, result)| result.map(|preview| (id, preview)));
    }

    fn update_quick(
        &mut self,
        focused: Option<&Entry>,
        neighbors: &[&Entry],
        open: bool,
        page: &[&Entry],
    ) {
        let current = focused.map(|entry| self.quick_key(entry));
        let focus = current.as_ref().filter(|_| open);
        self.focus_completed_load = None;
        if self.focus.as_ref() != focus {
            self.image_access.clear();
            self.pages.clear(&self.ctx);
            self.interactive.clear(&self.ctx);
            self.audio.clear(&self.ctx);
            self.focus_pool.retain(|_| false);
            self.focus_pending = false;
            self.focus_loading_since = None;
            self.focus = focus.cloned();
        }

        let mut warm: Vec<_> = focused
            .into_iter()
            .filter(|entry| self.prefetch && !open && self.nearby(entry, false))
            .chain(neighbors.iter().copied().filter(|_| self.prefetch))
            .map(|entry| (self.quick_key(entry), entry))
            .collect();
        let near = warm.len();
        let mut wanted = HashSet::with_capacity(warm.len() + page.len());
        wanted.extend(warm.iter().map(|(key, _)| key.clone()));
        let page_keys: HashSet<_> = page
            .iter()
            .map(|entry| Key::new(entry, QUICK_PIXELS))
            .collect();
        self.page_done.retain(|key| page_keys.contains(key));
        for entry in page {
            let key = Key::new(entry, QUICK_PIXELS);
            if focus != Some(&key) && wanted.insert(key.clone()) {
                warm.push((key, entry));
            }
        }
        self.warm_rejected
            .retain(|key| focus == Some(key) || wanted.contains(key));
        self.warm_pending
            .retain(|key, _| focus == Some(key) || wanted.contains(key));
        self.prediction_pool
            .retain(|id| self.warm_pending.values().any(|&wanted| id == wanted));

        if let Some((_, result)) = self.focus_pool.drain().pop() {
            self.focus_pending = false;
            if let (Some(key), Some(preview)) = (focus, result) {
                self.cache(key.clone(), preview);
            }
        }
        for (id, result) in self.prediction_pool.drain() {
            let key = self
                .warm_pending
                .iter()
                .find(|(_, pending)| **pending == id)
                .map(|(key, _)| key.clone());
            if let Some(key) = key {
                self.warm_pending.remove(&key);
                if page_keys.contains(&key) {
                    self.page_done.insert(key.clone());
                }
                if let Some(preview) = result {
                    if focus == Some(&key)
                        || warm[..near].iter().any(|(candidate, _)| candidate == &key)
                    {
                        self.store_warm(key, preview);
                    }
                } else {
                    self.warm_rejected.insert(key);
                }
            }
        }

        if let (Some(entry), Some(key)) = (focused, focus)
            && !self.cached.contains_key(key)
        {
            self.focus_loading_since.get_or_insert_with(Instant::now);
            if let Some(index) = self.warm_cache.iter().position(|(cached, _)| cached == key) {
                let (key, preview) = self.warm_cache.remove(index).unwrap();
                self.warm_bytes -= payload_bytes(&preview);
                self.cache(key, preview);
            } else if !self.focus_pending {
                let waiting = self.warm_pending.get(key).copied();
                if waiting.is_none()
                    || waiting.is_some_and(|id| self.prediction_pool.remove_pending(id))
                {
                    self.warm_pending.remove(key);
                    self.focus_pending = Self::submit(
                        &self.focus_pool,
                        &self.decoder,
                        0,
                        key.clone(),
                        entry,
                        self.provider(entry).cloned(),
                        false,
                    );
                }
            }
        }

        // Let an uncached visible preview start before filling the neighborhood again.
        if focus.is_some_and(|key| !self.cached.contains_key(key)) {
            return;
        }
        // A large-text viewer can carry the elapsed decode time into its first read.
        self.focus_completed_load = self.focus_loading_since.take();
        for (key, entry) in &warm {
            if !self.cached.contains_key(key)
                && !self.warm_pending.contains_key(key)
                && !self.warm_rejected.contains(key)
                && !self.page_done.contains(key)
                && !self.warm_cache.iter().any(|(cached, _)| cached == key)
            {
                self.next_id += 1;
                let id = self.next_id;
                if Self::submit(
                    &self.prediction_pool,
                    &self.decoder,
                    id,
                    key.clone(),
                    entry,
                    key.plugin_generation
                        .and_then(|_| self.provider(entry).cloned()),
                    true,
                ) {
                    self.warm_pending.insert(key.clone(), id);
                }
            }
        }
        for (key, _) in warm.iter().rev() {
            if let Some(id) = self.warm_pending.get(key) {
                self.prediction_pool.prioritize(*id);
            }
        }
    }

    fn store_warm(&mut self, key: Key, preview: Payload) {
        self.warm_bytes += payload_bytes(&preview);
        self.warm_cache.push_back((key, preview));
        while self.warm_bytes > WARM_CACHE_BYTES || self.warm_cache.len() > 32 {
            let (_, preview) = self.warm_cache.pop_front().unwrap();
            self.warm_bytes -= payload_bytes(&preview);
        }
    }

    fn submit(
        pool: &Pool,
        decoder: &Arc<Decode>,
        id: u64,
        key: Key,
        entry: &Entry,
        provider: Option<Arc<Provider>>,
        speculative: bool,
    ) -> bool {
        let decoder = decoder.clone();
        let kind = entry.kind;
        let archive = entry.archive.clone();
        pool.submit(id, move |cancel| {
            let mut notice = String::new();
            if let Some(provider) = provider {
                match (provider.decode)(&key, speculative, cancel) {
                    Ok(snapshot) => {
                        let images = match &snapshot {
                            Snapshot::Document(blocks)
                            | Snapshot::StyledDocument { blocks, .. } => {
                                if speculative
                                    && blocks
                                        .iter()
                                        .any(|block| matches!(block.kind, BlockKind::Image(_)))
                                {
                                    return None;
                                }
                                document_images(&key, blocks, cancel)
                            }
                            _ => Vec::new(),
                        };
                        if cancel.cancelled() {
                            return None;
                        }
                        let payload = Payload::Plugin(snapshot, images);
                        return (!speculative || payload_bytes(&payload) <= SPECULATIVE_BYTES)
                            .then_some(payload);
                    }
                    Err(_) if speculative || cancel.cancelled() => return None,
                    Err(error) => notice = error,
                }
            }
            let preview = decoder(&key, kind, archive.as_deref(), cancel);
            if speculative && matches!(preview, Preview::Unavailable) {
                return None;
            }
            let payload = Payload::Builtin(preview, notice);
            (!speculative || payload_bytes(&payload) <= SPECULATIVE_BYTES).then_some(payload)
        })
    }

    pub(crate) fn focus_started(&self) -> Option<Instant> {
        self.focus_loading_since
    }

    pub(crate) fn take_focus_completed_load(&mut self) -> Option<Instant> {
        self.focus_completed_load.take()
    }

    pub(crate) fn quick_preview(&self, entry: &Entry) -> Option<&CachedPreview> {
        self.cached.get(&self.quick_key(entry))
    }

    pub(crate) fn get(&mut self, entry: &Entry, size: u32) -> Option<&CachedPreview> {
        if size == QUICK_PIXELS {
            return self.quick_preview(entry);
        }
        let key = Key::new(entry, size);
        if size == GALLERY_PIXELS && !self.cached.contains_key(&key) {
            if let Some(&id) = self.gallery_pending.get(&key) {
                if self
                    .gallery_ready
                    .as_ref()
                    .is_some_and(|(ready, _)| *ready == id)
                {
                    let (_, preview) = self.gallery_ready.take().unwrap();
                    self.gallery_pending.remove(&key);
                    self.cache(key.clone(), preview);
                } else {
                    self.gallery_visible.insert(id);
                }
            } else {
                self.next_id += 1;
                let id = self.next_id;
                if Self::submit(
                    &self.gallery_pool,
                    &self.decoder,
                    id,
                    key.clone(),
                    entry,
                    None,
                    false,
                ) {
                    self.gallery_pending.insert(key.clone(), id);
                    self.gallery_visible.insert(id);
                }
            }
        }
        self.cached.get(&key)
    }

    pub(crate) fn preview_control_focused(&self, ctx: &egui::Context) -> bool {
        self.interactive.focused(ctx, false)
            || self.pages.button_focused(ctx)
            || self.audio.control_focused(ctx)
    }

    pub(crate) fn viewer_keyboard(&mut self, ctx: &egui::Context) {
        self.pages.keyboard(ctx);
        self.interactive.keyboard(ctx);
    }

    pub(crate) fn viewer_slider_focused(&self, ctx: &egui::Context) -> bool {
        self.interactive.focused(ctx, true) || self.audio.slider_focused(ctx)
    }

    pub(crate) fn show_interactive(
        &mut self,
        ui: &mut egui::Ui,
        entry: &Entry,
        frame: Arc<interactive::Frame>,
    ) -> Option<egui::Id> {
        let key = self.quick_key(entry);
        if self.focus.as_ref() != Some(&key) {
            return None;
        }
        let provider = self.provider(entry)?.clone();
        self.interactive
            .show(ui, &key, &provider, frame, &mut self.audio)
    }

    pub(crate) fn show_audio(&mut self, ui: &mut egui::Ui, entry: &Entry, info: &AudioInfo) {
        let key = self.quick_key(entry);
        if self.focus.as_ref() == Some(&key)
            && let Some(provider) = self.provider(entry).cloned()
        {
            self.audio.show(ui, &key, &provider, info);
        }
    }

    pub(crate) fn stop_obsolete_audio(&mut self, tab: &Tab, open: bool) {
        if self.audio.is_active()
            && (!open
                || self.quick_tab != Some(tab.id)
                || tab.pending_navigation().is_some()
                || tab
                    .current()
                    .is_none_or(|entry| self.focus.as_ref() != Some(&self.quick_key(entry))))
        {
            self.audio.clear(&self.ctx);
        }
    }

    pub(crate) fn show_page(&mut self, ui: &mut egui::Ui, entry: &Entry, first: &PageImage) {
        let key = self.quick_key(entry);
        if self.focus.as_ref() == Some(&key)
            && let Some(provider) = self.provider(entry).cloned()
        {
            self.pages.show(ui, &key, &provider, first);
        }
    }

    pub(crate) fn finish_frame(&mut self) {
        let pending = self.gallery_pending.len();
        self.gallery_ready = None;
        self.gallery_pool
            .retain(|id| self.gallery_visible.contains(&id));
        self.gallery_pending
            .retain(|_, id| self.gallery_visible.contains(id));
        self.gallery_visible.clear();
        if self.gallery_pending.len() < pending {
            self.ctx.request_repaint();
        }
    }

    fn cache(&mut self, key: Key, payload: Payload) {
        let bytes = payload_bytes(&payload);
        let cached = match payload {
            Payload::Builtin(preview, notice) => {
                if !notice.is_empty() {
                    self.notices.insert(key.clone(), notice);
                }
                match preview {
                    Preview::Image {
                        size,
                        original_size,
                        rgba,
                    } => self.texture(&key, size, &rgba, Some(original_size)),
                    Preview::Text(text) => CachedPreview::Text(text),
                    Preview::Unavailable => CachedPreview::None,
                }
            }
            Payload::Plugin(snapshot, images) => match snapshot {
                Snapshot::Document(blocks) => self.cache_document(blocks, images, None),
                Snapshot::StyledDocument { blocks, style } => {
                    self.cache_document(blocks, images, Some(style))
                }
                Snapshot::Interactive {
                    interaction,
                    content,
                } => interactive::Frame::new(&self.ctx, &key, interaction, *content)
                    .map_or(CachedPreview::None, CachedPreview::Interactive),
                Snapshot::Audio(info) => CachedPreview::Audio(info),
                // PCM is accepted only by an active session, never by prepare or prefetch.
                Snapshot::Pcm { .. } | Snapshot::Video(_) | Snapshot::TimedVideo(_) => {
                    CachedPreview::None
                }
                Snapshot::Surface {
                    width,
                    height,
                    rgba,
                    page,
                    ..
                } => {
                    let size = [width as usize, height as usize];
                    if let Some(info) = page {
                        CachedPreview::Page(PageImage::new(&self.ctx, &key, size, &rgba, info))
                    } else {
                        self.texture(&key, size, &rgba, None)
                    }
                }
            },
        };
        self.cached.insert(key.clone(), cached);
        self.order.push_back((key, bytes));
        self.cached_bytes += bytes;
        while self.order.len() > PREVIEW_CACHE_CAPACITY || self.cached_bytes > DISPLAY_CACHE_BYTES {
            if let Some((old, bytes)) = self.order.pop_front() {
                self.cached.remove(&old);
                self.notices.remove(&old);
                self.cached_bytes -= bytes;
                if self.focus.as_ref() == Some(&old) {
                    self.focus_completed_load = None;
                    self.ctx.request_repaint();
                }
            }
        }
    }

    fn cache_document(
        &self,
        blocks: Vec<Block>,
        images: Vec<DecodedDocumentImage>,
        style: Option<Box<DocumentStyle>>,
    ) -> CachedPreview {
        let images = images
            .into_iter()
            .map(|image| DocumentImage {
                block: image.block,
                texture: self.ctx.load_texture(
                    "document image",
                    ColorImage::from_rgba_unmultiplied(image.size, &image.rgba),
                    egui::TextureOptions::LINEAR,
                ),
            })
            .collect();
        CachedPreview::Document(blocks, images, style)
    }

    fn texture(
        &self,
        key: &Key,
        size: [usize; 2],
        rgba: &[u8],
        original_size: Option<[u32; 2]>,
    ) -> CachedPreview {
        let image = ColorImage::from_rgba_unmultiplied(size, rgba);
        let texture = self.ctx.load_texture(
            crate::path_label(&key.path),
            image,
            egui::TextureOptions::LINEAR,
        );
        CachedPreview::Image {
            texture,
            size: vec2(size[0] as f32, size[1] as f32),
            original_size,
        }
    }
}

const MAX_IMAGES: usize = 8;
const IMAGE_PIXELS: u32 = 512;

fn document_images(
    key: &Key,
    blocks: &[Block],
    cancel: &Cancellation,
) -> Vec<DecodedDocumentImage> {
    blocks
        .iter()
        .enumerate()
        .filter_map(|(index, block)| match &block.kind {
            BlockKind::Image(destination) => Some((index, destination)),
            _ => None,
        })
        .take(MAX_IMAGES)
        .take_while(|_| !cancel.cancelled())
        .filter_map(|(block, destination)| {
            let Preview::Image { size, rgba, .. } =
                engine::preview_document_image(&key.path, destination, IMAGE_PIXELS, cancel)
            else {
                return None;
            };
            Some(DecodedDocumentImage { block, size, rgba })
        })
        .collect()
}

fn document_bytes(blocks: &Vec<Block>) -> usize {
    blocks.capacity() * size_of::<Block>()
        + blocks
            .iter()
            .map(|block| {
                let destination_bytes = match &block.kind {
                    BlockKind::Image(destination) => destination.capacity(),
                    _ => 0,
                };
                destination_bytes
                    + block.text.capacity()
                    + block.runs.capacity() * size_of::<deshcmd_viewer_host::native::TextRun>()
            })
            .sum::<usize>()
}

fn payload_bytes(payload: &Payload) -> usize {
    match payload {
        Payload::Builtin(preview, notice) => {
            notice.capacity()
                + match preview {
                    Preview::Image { rgba, .. } => rgba.capacity(),
                    Preview::Text(text) => text.capacity(),
                    Preview::Unavailable => 0,
                }
        }
        Payload::Plugin(snapshot, images) => {
            snapshot_bytes(snapshot)
                + images.capacity() * size_of::<DocumentImage>()
                + images
                    .iter()
                    .map(|image| image.rgba.capacity())
                    .sum::<usize>()
        }
    }
}

fn snapshot_bytes(snapshot: &Snapshot) -> usize {
    match snapshot {
        Snapshot::Interactive {
            interaction,
            content,
        } => interaction.bytes() + snapshot_bytes(content),
        Snapshot::Surface { rgba, page, .. } => {
            rgba.capacity() + page.map_or(0, |_| size_of::<deshcmd_viewer_host::native::PageInfo>())
        }
        Snapshot::Video(video) => {
            size_of::<deshcmd_viewer_host::native::VideoPoster>() + video.image.rgba.capacity()
        }
        Snapshot::TimedVideo(frame) => frame.as_ref().map_or(0, |frame| frame.rgba.capacity()),
        Snapshot::Audio(info) => size_of::<AudioInfo>() + info.title.capacity(),
        Snapshot::Pcm { frames, .. } => frames.capacity() * size_of::<[f32; 2]>(),
        Snapshot::Document(blocks) => document_bytes(blocks),
        Snapshot::StyledDocument { blocks, .. } => {
            document_bytes(blocks) + size_of::<DocumentStyle>()
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(all(test, feature = "perf"))]
mod benchmark;
