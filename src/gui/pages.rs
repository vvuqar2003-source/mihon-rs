//! Keeps the pages around the one being read decoded, so turning a page is immediate.

use super::*;

/// (manga index, chapter index, page index) within the current session.
pub(super) type PageKey = (usize, usize, usize);

const KEEP_BEHIND: usize = 1;
const LOAD_AHEAD: usize = 2;
/// Opens a chapter at its last page before its page list is known; clamped once it is.
pub(super) const LAST_PAGE: usize = usize::MAX / 2;

/// A decoded page on the GPU. Long strips can exceed the largest texture a GPU accepts, so they
/// are kept as a stack of tiles.
#[derive(Clone)]
pub(super) struct PageTexture {
    tiles: Vec<egui::TextureHandle>,
    pub(super) size: [usize; 2],
}

impl PageTexture {
    pub(super) fn upload(ctx: &egui::Context, name: &str, image: egui::ColorImage) -> Self {
        let limit = ctx.input(|i| i.max_texture_side);
        let image = fit_width(image, limit);
        let size = image.size;
        let load = |image| ctx.load_texture(name, image, egui::TextureOptions::LINEAR);
        let tiles = if size[1] <= limit {
            vec![load(image)]
        } else {
            image
                .pixels
                .chunks(limit * size[0])
                .map(|pixels| {
                    load(egui::ColorImage {
                        size: [size[0], pixels.len() / size[0]],
                        pixels: pixels.to_vec(),
                    })
                })
                .collect()
        };
        Self { tiles, size }
    }

    pub(super) fn paint(&self, painter: &egui::Painter, rect: egui::Rect) {
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        let scale = rect.height() / self.size[1].max(1) as f32;
        let mut top = rect.top();
        for tile in &self.tiles {
            let bottom = top + tile.size()[1] as f32 * scale;
            let part = egui::Rect::from_x_y_ranges(rect.x_range(), top..=bottom);
            painter.image(tile.id(), part, uv, egui::Color32::WHITE);
            top = bottom;
        }
    }
}

/// Shrinks an image that is wider than a texture may be, keeping its shape.
fn fit_width(image: egui::ColorImage, limit: usize) -> egui::ColorImage {
    let [width, height] = image.size;
    if width <= limit {
        return image;
    }
    let step = width.div_ceil(limit);
    let size = [width / step, (height / step).max(1)];
    let pixels = (0..size[1])
        .flat_map(|y| (0..size[0]).map(move |x| (x, y)))
        .map(|(x, y)| image.pixels[y * step * width + x * step])
        .collect();
    egui::ColorImage { size, pixels }
}

#[derive(Default)]
pub(super) struct PageCache {
    pages: HashMap<PageKey, PageTexture>,
    pending: HashSet<PageKey>,
}

impl PageCache {
    pub(super) fn is_empty(&self) -> bool {
        self.pages.is_empty() && self.pending.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.pages.clear();
        self.pending.clear();
    }
}

/// Upcoming pages first, then the previous one, in the order they should be fetched.
/// The first page of the next chapter counts as the page after the last one.
fn neighbours((manga, chapter, page): PageKey, total: usize, next_ready: bool) -> Vec<PageKey> {
    let mut keys: Vec<PageKey> = (page + 1..total)
        .take(LOAD_AHEAD)
        .map(|next| (manga, chapter, next))
        .collect();
    if next_ready && keys.len() < LOAD_AHEAD {
        keys.push((manga, chapter + 1, 0));
    }
    keys.extend(
        (1..=KEEP_BEHIND)
            .filter_map(|back| page.checked_sub(back))
            .map(|previous| (manga, chapter, previous)),
    );
    keys
}

impl ReaderApp {
    /// Shows a page that is already decoded. Returns false when it still has to be loaded.
    pub(super) fn show_cached_page(&mut self, key: PageKey) -> bool {
        self.current = self.page_cache.pages.get(&key).cloned();
        self.page_loading = self.current.is_none();
        self.current.is_some()
    }

    pub(super) fn start_page_load(&mut self, ctx: &egui::Context, key: PageKey) {
        let Some(chapter) = self.chapter_at(key.1) else { return };
        let Some(page_ref) = chapter.pages.get(key.2).cloned() else { return };
        let path = chapter.path.clone();
        if !self.page_cache.pending.insert(key) {
            return;
        }
        self.spawn_page_load(ctx, key, page_ref, path);
    }

    /// Reads or downloads one page in the background; the result arrives as `PageFetched`.
    pub(super) fn spawn_page_load(
        &self,
        ctx: &egui::Context,
        key: PageKey,
        page_ref: PageRef,
        path: PathBuf,
    ) {
        let PageRef::Local(name) = page_ref else {
            self.spawn_page_fetch(ctx, key, page_ref);
            return;
        };
        let tx = self.ext_tx.clone();
        let ctx = ctx.clone();
        let (manga_idx, chapter_idx, page) = key;
        thread::spawn(move || {
            let result =
                local::read_page(&path, &name).and_then(|bytes| decode_page_bitmap(&bytes));
            let _ = tx.send(ExtMsg::PageFetched {
                manga_idx,
                chapter_idx,
                page,
                result,
            });
            ctx.request_repaint();
        });
    }

    pub(super) fn paged_page_fetched(
        &mut self,
        ctx: &egui::Context,
        key: PageKey,
        result: Result<egui::ColorImage, String>,
    ) {
        self.page_cache.pending.remove(&key);
        if !self.reader_open {
            return;
        }
        let shown = self.current_key == Some(key);
        // Failed neighbours stay quiet and are requested again when the reader reaches them.
        match result {
            Ok(bitmap) if shown || self.page_neighbours().contains(&key) => {
                let texture = PageTexture::upload(ctx, "reader-page", bitmap);
                self.page_cache.pages.insert(key, texture);
                if shown {
                    self.set_page_image(key);
                }
                self.load_neighbours(ctx);
            }
            Err(error) if shown => {
                self.page_loading = false;
                self.page_error = Some(error);
            }
            // Flipped past before it arrived; its place in the queue is free again.
            Ok(_) => self.load_neighbours(ctx),
            Err(_) => (),
        }
    }

    fn page_neighbours(&self) -> Vec<PageKey> {
        let (Some(manga), Some(chapter)) = (self.selected_manga, self.selected_chapter) else {
            return Vec::new();
        };
        let total = self.chapter().map_or(0, |chapter| chapter.pages.len());
        // A downloaded chapter switches to its archive when it opens.
        let next_ready = self.chapter_at(chapter + 1).is_some_and(|next| {
            next.pages_loaded
                && !next.pages.is_empty()
                && (next.online_url.is_none() || !self.is_downloaded(manga, &next.name))
        });
        neighbours((manga, chapter, self.page), total, next_ready)
    }

    fn is_downloaded(&self, manga: usize, chapter: &str) -> bool {
        self.downloaded
            .contains_key(&(self.mangas[manga].name.clone(), chapter.to_owned()))
    }

    /// Drops pages that are out of reach and loads the missing ones around the current page.
    pub(super) fn load_neighbours(&mut self, ctx: &egui::Context) {
        let wanted = self.page_neighbours();
        let current = self.current_key;
        self.page_cache
            .pages
            .retain(|key, _| Some(*key) == current || wanted.contains(key));
        // The visible page always goes first.
        if self.page_loading {
            return;
        }
        self.preload_next_chapter(ctx);
        // Extensions answer one request at a time, so a longer queue would only delay a jump
        // to another page. Archives can be read side by side.
        let remote = self
            .chapter()
            .and_then(|chapter| chapter.pages.first())
            .is_some_and(|page| matches!(page, PageRef::Remote(_)));
        let limit = if remote { 1 } else { LOAD_AHEAD };
        for key in wanted {
            if self.page_cache.pending.len() >= limit {
                break;
            }
            if !self.page_cache.pages.contains_key(&key) {
                self.start_page_load(ctx, key);
            }
        }
    }

    /// Fetches the next chapter's page list while the last pages are being read.
    pub(super) fn preload_next_chapter(&mut self, ctx: &egui::Context) {
        let (Some(manga), Some(chapter)) = (self.selected_manga, self.selected_chapter) else {
            return;
        };
        let total = self.chapter().map_or(0, |chapter| chapter.pages.len());
        let page = self.reader_current_page_index();
        let next = (manga, chapter + 1);
        if page + 1 + LOAD_AHEAD < total
            || self.loading_pages.is_some()
            || self.preload_tried == Some(next)
        {
            return;
        }
        let Some(target) = self.chapter_at(next.1) else { return };
        if target.pages_loaded || target.online_url.is_none() || self.is_downloaded(manga, &target.name) {
            return;
        }
        self.preload_tried = Some(next);
        self.preloading_pages = Some(next);
        self.spawn_page_list(ctx, next);
    }

    pub(super) fn spawn_page_list(&self, ctx: &egui::Context, (manga_idx, chapter_idx): (usize, usize)) {
        let Some(manga) = self.mangas.get(manga_idx) else { return };
        let Some(chapter) = manga.chapters.as_ref().and_then(|list| list.get(chapter_idx)) else {
            return;
        };
        let title = manga.id();
        let source_id = manga.online_source.clone().unwrap_or_default();
        let source = self
            .online_sources
            .iter()
            .find(|source| source.id == source_id)
            .cloned();
        let url = chapter.online_url.clone().unwrap_or_default();
        let name = chapter.name.clone();
        let memo = chapter.online_memo.clone();
        let tx = self.ext_tx.clone();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let result = match source {
                Some(source) => online_pages(&source, &url, &name, &memo),
                None => Err(crate::trf!("'{source_id}' çevrimiçi kaynağı kullanılamıyor", "Online source '{source_id}' is unavailable")),
            };
            let _ = tx.send(ExtMsg::PagesDone { title, chapter_idx, chapter_url: url, result });
            ctx.request_repaint();
        });
    }

    /// Loads the failed page or page list again.
    pub(super) fn retry_reader(&mut self, ctx: &egui::Context) {
        let Some(chapter_idx) = self.selected_chapter else { return };
        self.page_error = None;
        if self.chapter().is_some_and(|chapter| !chapter.pages.is_empty()) {
            self.current_key = None;
            self.load_page(ctx);
        } else {
            self.relist_local_pages(chapter_idx);
            self.open_chapter(ctx, chapter_idx, self.page);
        }
    }

    /// Reads a local chapter that could not be opened again, e.g. after reconnecting a drive.
    fn relist_local_pages(&mut self, chapter_idx: usize) {
        let Some(chapter) = self
            .selected_manga
            .and_then(|manga| self.mangas.get_mut(manga)?.chapters.as_mut()?.get_mut(chapter_idx))
            .filter(|chapter| chapter.online_url.is_none())
        else {
            return;
        };
        match local::list_pages(&chapter.path) {
            Ok(pages) => {
                chapter.pages = pages.into_iter().map(PageRef::Local).collect();
                chapter.error = None;
            }
            Err(error) => chapter.error = Some(error),
        }
    }

    /// Centred loading or error text, with a retry button for errors.
    pub(super) fn reader_message(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let pal = self.reader_pal();
        let loading_list = self.loading_pages.is_some();
        let error = self.page_error.clone().filter(|_| !loading_list && !self.page_loading);
        let failed = error.is_some();
        let message = error.unwrap_or_else(|| {
            crate::i18n::t(if loading_list { "Sayfalar yükleniyor..." } else { "Sayfa yükleniyor..." }).to_string()
        });
        let mut retry = false;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.40).max(0.0));
            ui.add(
                egui::Label::new(
                    egui::RichText::new(message)
                        .font(ui_theme::font_medium(16.0))
                        .color(if failed { pal.error } else { pal.on_surface_variant }),
                )
                .wrap(),
            );
            if failed {
                ui.add_space(12.0);
                retry = ui_theme::m3_button(
                    ui,
                    &pal,
                    ButtonKind::Outlined,
                    &crate::trf!("Yeniden dene", "Try again"),
                    None,
                    true,
                )
                .clicked();
            }
        });
        if retry {
            self.retry_reader(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_beyond_the_texture_limit_become_tiles_that_cover_the_whole_page() {
        let ctx = egui::Context::default();
        let limit = ctx.input(|i| i.max_texture_side);
        let page = |w, h| egui::ColorImage::new([w, h], egui::Color32::WHITE);
        let strip = PageTexture::upload(&ctx, "strip", page(4, limit * 2 + 10));
        let rows: Vec<usize> = strip.tiles.iter().map(|tile| tile.size()[1]).collect();
        assert_eq!(rows, [limit, limit, 10]);
        assert_eq!(strip.size, [4, limit * 2 + 10]);
        let wide = PageTexture::upload(&ctx, "wide", page(limit * 2, 10));
        assert_eq!(wide.size, [limit, 5]);
    }

    #[test]
    fn neighbours_load_forward_first_and_continue_into_a_ready_chapter() {
        assert_eq!(neighbours((1, 4, 3), 10, true), [(1, 4, 4), (1, 4, 5), (1, 4, 2)]);
        assert_eq!(neighbours((1, 4, 0), 10, true), [(1, 4, 1), (1, 4, 2)]);
        assert_eq!(neighbours((1, 4, 8), 10, true), [(1, 4, 9), (1, 5, 0), (1, 4, 7)]);
        assert_eq!(neighbours((1, 4, 9), 10, false), [(1, 4, 8)]);
        assert_eq!(neighbours((1, 4, 0), 1, true), [(1, 5, 0)]);
        assert!(neighbours((0, 0, 0), 0, false).is_empty());
    }
}
