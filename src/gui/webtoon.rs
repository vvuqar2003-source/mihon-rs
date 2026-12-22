//! Continuous (Webtoon) reading: one long strip whose unread pages have an estimated height, so
//! any page can be shown without loading everything above it.

use super::*;

/// Height of a page that has not been decoded yet, relative to its width.
const TYPICAL_RATIO: f32 = 1.42;
/// Room below the last page for the way into the next chapter.
const FOOTER: f32 = 132.0;
/// Pages this far outside the loading range are dropped.
const KEEP_EXTRA: f32 = 1000.0;

#[derive(Default)]
pub(super) struct Strip {
    pub(super) pending: HashSet<usize>,
    /// Topmost visible page, or the last page once the end of the strip is on screen.
    pub(super) focus: usize,
    textures: HashMap<usize, PageTexture>,
    sizes: HashMap<usize, [usize; 2]>,
    errors: HashMap<usize, String>,
    /// Page the view holds on to, and where the view starts relative to it in page heights.
    /// Negative when the page begins below the top of the view.
    place: (usize, f32),
    /// Scroll position the last frame ended on.
    offset: f32,
    tops: Vec<f32>,
    view_height: f32,
    /// Distance a page key still has to scroll.
    glide: f32,
}

impl Strip {
    pub(super) fn is_empty(&self) -> bool {
        self.textures.is_empty() && self.sizes.is_empty() && self.pending.is_empty()
    }

    /// Starts over with `page` at the top of the view.
    pub(super) fn open(&mut self, page: usize) {
        *self = Self {
            focus: page,
            place: (page, 0.0),
            ..Self::default()
        };
    }

    fn go_to(&mut self, page: usize, within: f32) {
        self.focus = page;
        self.place = (page, within);
        self.glide = 0.0;
        self.tops.clear();
    }

    fn at_bottom(&self) -> bool {
        self.tops.last().is_some_and(|end| {
            self.offset + self.view_height >= end + FOOTER - 2.0
        })
    }
}

/// Top edge of every page, followed by the bottom edge of the last one.
fn page_tops(sizes: &HashMap<usize, [usize; 2]>, total: usize, width: f32) -> Vec<f32> {
    let ratio = |[w, h]: [usize; 2]| h as f32 / w.max(1) as f32;
    let estimate = if sizes.is_empty() {
        TYPICAL_RATIO
    } else {
        sizes.values().map(|size| ratio(*size)).sum::<f32>() / sizes.len() as f32
    };
    let mut tops = Vec::with_capacity(total + 1);
    let mut y = 0.0;
    for page in 0..total {
        tops.push(y);
        let ratio = sizes.get(&page).map_or(estimate, |size| ratio(*size));
        y += (ratio * width).ceil().max(1.0);
    }
    tops.push(y);
    tops
}

fn page_at(tops: &[f32], offset: f32) -> usize {
    tops.partition_point(|top| *top <= offset + 1.0)
        .saturating_sub(1)
        .min(tops.len().saturating_sub(2))
}

/// Holds on to the first visible page of known height. The height of a page above it may still
/// change, and that must not push the page being read out of view.
fn place_at(tops: &[f32], view: egui::Rangef, known: impl Fn(usize) -> bool) -> (usize, f32) {
    let top = page_at(tops, view.min);
    let page = (top..tops.len().saturating_sub(1))
        .take_while(|&page| tops[page] < view.max)
        .find(|&page| known(page))
        .unwrap_or(top);
    let height = tops[page + 1] - tops[page];
    (page, ((view.min - tops[page]) / height).min(1.0))
}

fn offset_of(tops: &[f32], (page, within): (usize, f32)) -> f32 {
    let page = page.min(tops.len().saturating_sub(2));
    (tops[page] + (tops[page + 1] - tops[page]) * within).max(0.0)
}

/// Pages between `behind` above and `ahead` below the view, nearest first.
fn pages_around(tops: &[f32], view: egui::Rangef, behind: f32, ahead: f32) -> Vec<usize> {
    let distance = |page: usize| {
        let below = tops[page] - view.max;
        let above = view.min - tops[page + 1];
        // Pages in view tie and keep reading order; one that only touches the edge comes after.
        below.max(above * 1.5).max(-0.01)
    };
    let mut pages: Vec<usize> = (0..tops.len().saturating_sub(1))
        .filter(|&page| tops[page] <= view.max + ahead && tops[page + 1] >= view.min - behind)
        .collect();
    pages.sort_by(|a, b| distance(*a).total_cmp(&distance(*b)));
    pages
}

impl ReaderApp {
    pub(super) fn webtoon_page_fetched(
        &mut self,
        ctx: &egui::Context,
        page: usize,
        result: Result<egui::ColorImage, String>,
    ) {
        self.webtoon.pending.remove(&page);
        match result {
            Ok(bitmap) => {
                let texture = PageTexture::upload(ctx, &format!("strip-{page}"), bitmap);
                self.webtoon.sizes.insert(page, texture.size);
                self.webtoon.textures.insert(page, texture);
                self.webtoon.errors.remove(&page);
            }
            Err(error) => {
                self.webtoon.errors.insert(page, error);
            }
        }
    }

    fn webtoon_request_page(&mut self, ctx: &egui::Context, page: usize) {
        let (Some(manga_idx), Some(chapter_idx)) = (self.selected_manga, self.selected_chapter)
        else {
            return;
        };
        let Some(chapter) = self.chapter() else { return };
        let Some(page_ref) = chapter.pages.get(page).cloned() else { return };
        let path = chapter.path.clone();
        self.webtoon.pending.insert(page);
        self.spawn_page_load(ctx, (manga_idx, chapter_idx, page), page_ref, path);
    }

    pub(super) fn webtoon_jump(&mut self, page: usize) {
        self.webtoon.go_to(page, 0.0);
        self.request_webtoon_progress(page);
    }

    /// Requests a progress update when the view actually moves to another page; merely opening a
    /// chapter does not create a progress entry.
    fn request_webtoon_progress(&mut self, page: usize) {
        self.page = page;
        self.reading_session.pending = Some(page);
    }

    pub(super) fn webtoon_keys(&mut self, ctx: &egui::Context) {
        use egui::Key;
        let bindings = &self.settings.key_bindings;
        let (screens, home, end) = ctx.input(|i| {
            let pressed = |key: Key| i.key_pressed(key) && !bindings.owns_key(key);
            let space = pressed(Key::Space);
            let down = pressed(Key::PageDown) || (space && !i.modifiers.shift);
            let up = pressed(Key::PageUp) || (space && i.modifiers.shift);
            (
                f32::from(down as u8) - f32::from(up as u8),
                pressed(Key::Home),
                pressed(Key::End),
            )
        });
        let total = self.chapter().map_or(0, |chapter| chapter.pages.len());
        if total == 0 {
            return;
        }
        if home {
            self.webtoon_jump(0);
        } else if end {
            self.webtoon.go_to(total - 1, 1.0);
            self.request_webtoon_progress(total - 1);
        } else if screens > 0.0 && self.webtoon.at_bottom() {
            if ctx.input(|i| {
                [Key::PageDown, Key::Space].into_iter().any(|key| {
                    !bindings.owns_key(key) && settings::pressed_once(i, key)
                        && (key != Key::Space || !i.modifiers.shift)
                })
            }) {
                self.jump_chapter(ctx, 1);
            }
        } else {
            self.webtoon.glide += screens * self.webtoon.view_height * 0.85;
        }
    }

    pub(super) fn reader_webtoon_ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, paused: bool) {
        let pal = self.reader_pal();
        let total = self.chapter().map_or(0, |chapter| chapter.pages.len());
        if total == 0 {
            self.reader_message(ui, ctx);
            return;
        }
        #[cfg(translation)]
        let translation_keys: Vec<Option<crate::translation::TranslationKey>> =
            if self.translation_enabled {
                self.chapter()
                    .filter(|chapter| chapter.path.starts_with(&self.download_root))
                    .map(|chapter| {
                        chapter
                            .pages
                            .iter()
                            .map(|page_ref| match page_ref {
                                PageRef::Local(page_name) => {
                                    Some(self.translation_key_for_page(&chapter.path, page_name))
                                }
                                PageRef::Remote(_) => None,
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
        let next_chapter = self
            .selected_chapter
            .and_then(|index| self.chapter_at(index + 1))
            .map(|chapter| chapter.name.clone());

        let dt = ctx.input(|i| i.stable_dt.clamp(0.001, 0.05));
        let key_scroll = ctx.input(|i| {
            if paused { return 0.; }
            let bindings = &self.settings.key_bindings;
            let down = f32::from(bindings.any_down(i, BindAction::ScrollDown) as u8);
            let up = f32::from(bindings.any_down(i, BindAction::ScrollUp) as u8);
            (down - up) * KEY_SCROLL_SPEED * dt
        });
        if paused || key_scroll != 0.0 {
            self.webtoon.glide = 0.0;
        }
        let glide = if self.settings.reduce_motion || self.webtoon.glide.abs() < 1.0 {
            self.webtoon.glide
        } else {
            self.webtoon.glide * (1.0 - (-dt * 14.0).exp())
        };
        self.webtoon.glide -= glide;
        if key_scroll != 0.0 || glide != 0.0 {
            ctx.request_repaint();
        }

        let view_height = ui.available_height();
        let full_width = ui.available_width().max(100.0);
        let width = (full_width * self.webtoon_zoom).clamp(80.0, full_width);
        let tops = page_tops(&self.webtoon.sizes, total, width);
        let height = tops[total] + FOOTER;
        let furthest = (height - view_height).max(0.0);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("reader_webtoon")
            .auto_shrink([false, false])
            .animated(false);
        // Heights change as pages arrive and with zoom. Hold on to the page being read instead of
        // the distance from the top.
        let mut expected = self.webtoon.offset;
        if tops != self.webtoon.tops || view_height != self.webtoon.view_height {
            expected = offset_of(&tops, self.webtoon.place).min(furthest);
            scroll = scroll.vertical_scroll_offset(expected);
        }
        let mut retry = None;
        let mut next = false;
        let output = scroll.show_viewport(ui, |ui, viewport| {
            let step = key_scroll + glide;
            if step != 0.0 {
                ui.scroll_with_delta_animation(
                    egui::vec2(0.0, -step),
                    egui::style::ScrollAnimation::none(),
                );
            }
            let (strip, _) =
                ui.allocate_exact_size(egui::vec2(full_width, height), egui::Sense::hover());
            let left = strip.left() + (full_width - width) * 0.5;
            for page in pages_around(&tops, viewport.y_range(), 0.0, 0.0) {
                // Overlap neighbours by a fraction of a pixel to hide the seam between them.
                let rect = egui::Rect::from_min_max(
                    egui::pos2(left, strip.top() + tops[page] - if page > 0 { 0.6 } else { 0.0 }),
                    egui::pos2(left + width, strip.top() + tops[page + 1] + 0.6),
                );
                let original = self.webtoon.textures.get(&page);
                #[cfg(translation)]
                let shown = translation_keys
                    .get(page)
                    .and_then(|key| self.translation_cache.get(key.as_ref()?))
                    .or(original);
                #[cfg(not(translation))]
                let shown = original;
                if let Some(texture) = shown {
                    texture.paint(ui.painter(), rect);
                    continue;
                }
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_rgb(18, 18, 22));
                // Keep the text in view on pages taller than the window.
                let label = rect.intersect(ui.clip_rect()).center();
                let line = |offset: f32, text: String, size: f32, color| {
                    ui.painter().text(
                        label + egui::vec2(0.0, offset),
                        egui::Align2::CENTER_CENTER,
                        text,
                        ui_theme::font_regular(size),
                        color,
                    );
                };
                if let Some(error) = self.webtoon.errors.get(&page) {
                    line(-12.0, error.clone(), 14.0, pal.error);
                    line(12.0, crate::i18n::t("Yeniden denemek için dokunun").to_string(), 12.0, pal.on_surface_variant);
                    if ui
                        .interact(rect, ui.id().with(("retry", page)), egui::Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        retry = Some(page);
                    }
                } else {
                    let text = crate::trf!("Sayfa {} yükleniyor...", "Loading page {}...", page + 1);
                    line(0.0, text, 13.0, pal.on_surface_variant);
                }
            }
            if viewport.max.y > tops[total] {
                let footer = egui::Rect::from_min_max(
                    egui::pos2(strip.left(), strip.top() + tops[total] + 28.0),
                    strip.max,
                );
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(footer), |ui| {
                    ui.vertical_centered(|ui| match &next_chapter {
                        Some(name) => {
                            ui.label(
                                egui::RichText::new(name)
                                    .font(ui_theme::font_medium(14.0))
                                    .color(pal.on_surface_variant),
                            );
                            ui.add_space(8.0);
                            next = ui_theme::m3_button(
                                ui,
                                &pal,
                                ButtonKind::Filled,
                                crate::i18n::t("Sonraki bölüm"),
                                Some(Icon::ArrowRight),
                                true,
                            )
                            .clicked();
                        }
                        None => {
                            ui.label(
                                egui::RichText::new(no_newer_chapters())
                                    .font(ui_theme::font_medium(14.0))
                                    .color(pal.on_surface_variant),
                            );
                        }
                    });
                });
            }
        });

        let offset = output.state.offset.y;
        let view = egui::Rangef::new(offset, offset + view_height);
        let moved = offset != expected;
        if moved {
            self.webtoon.place =
                place_at(&tops, view, |page| self.webtoon.sizes.contains_key(&page));
        }
        self.webtoon.offset = offset;
        self.webtoon.view_height = view_height;
        // A short last page never reaches the top of the view, so seeing its end counts.
        // Estimated heights can put the end on screen too early.
        let finished = pages_around(&tops, view, 0.0, 0.0)
            .iter()
            .all(|page| self.webtoon.sizes.contains_key(page))
            && offset + view_height >= tops[total] - 1.0;
        let focus = if finished {
            total - 1
        } else if moved {
            page_at(&tops, offset)
        } else {
            self.webtoon.focus.min(total - 1)
        };
        if focus != self.webtoon.focus || (finished && total == 1 && self.page_unread(0)) {
            self.webtoon.focus = focus;
            self.request_webtoon_progress(focus);
        }

        self.record_displayed_page(self.webtoon.textures.contains_key(&focus));

        let keep = pages_around(
            &tops,
            view,
            WEBTOON_PREFETCH_BEHIND + KEEP_EXTRA,
            WEBTOON_PREFETCH_AHEAD + KEEP_EXTRA,
        );
        self.webtoon.textures.retain(|page, _| keep.contains(page));
        if let Some(page) = retry {
            self.webtoon.errors.remove(&page);
        }
        let remote = self
            .chapter()
            .and_then(|chapter| chapter.pages.first())
            .is_some_and(|page| matches!(page, PageRef::Remote(_)));
        let limit = if remote { 2 } else { 3 };
        for page in pages_around(&tops, view, WEBTOON_PREFETCH_BEHIND, WEBTOON_PREFETCH_AHEAD) {
            if self.webtoon.pending.len() >= limit {
                break;
            }
            if !self.webtoon.textures.contains_key(&page)
                && !self.webtoon.pending.contains(&page)
                && !self.webtoon.errors.contains_key(&page)
            {
                self.webtoon_request_page(ctx, page);
            }
        }
        self.preload_next_chapter(ctx);
        #[cfg(translation)]
        self.webtoon_translations(ui, ctx, &tops, view, &translation_keys);
        self.webtoon.tops = tops;
        if next {
            self.jump_chapter(ctx, 1);
        }
    }

    fn page_unread(&self, page: usize) -> bool {
        let (Some(manga), Some(chapter)) = (self.selected_manga, self.chapter()) else {
            return false;
        };
        self.progress
            .get(&self.mangas[manga].name, &chapter.name)
            .map_or(true, |entry| entry.page < page)
    }

    #[cfg(translation)]
    fn webtoon_translations(
        &mut self,
        ui: &egui::Ui,
        ctx: &egui::Context,
        tops: &[f32],
        view: egui::Rangef,
        keys: &[Option<crate::translation::TranslationKey>],
    ) {
        let mut pages = Vec::new();
        if !keys.is_empty() {
            pages = pages_around(tops, view, WEBTOON_TRANSLATE_BEHIND, WEBTOON_TRANSLATE_AHEAD);
            pages.truncate(WEBTOON_TRANSLATE_NEAR_PAGES);
        }
        self.webtoon_translation_pages = pages.clone();
        for page in pages {
            if self.translation_pending.len() >= WEBTOON_TRANSLATE_MAX_PENDING {
                break;
            }
            self.request_webtoon_page_translation(ctx, page);
        }
        if !self.translation_enabled {
            return;
        }
        let Some(key) = self.current_translation_key() else { return };
        let pal = self.reader_pal();
        if let Some(error) = self.translation_errors.get(&key) {
            reader_status_overlay(ui, &pal, error, pal.error);
        } else if self
            .translation_pending_keys
            .iter()
            .any(|pending| pending.chapter_path == key.chapter_path)
        {
            let text = crate::trf!("Çevriliyor…", "Translating…");
            reader_status_overlay(ui, &pal, &text, pal.on_surface_variant);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_pages_use_the_average_shape_of_known_ones() {
        assert_eq!(page_tops(&HashMap::new(), 2, 100.0), [0.0, 142.0, 284.0]);
        let sizes = HashMap::from([(0, [100, 200]), (2, [100, 400])]);
        assert_eq!(page_tops(&sizes, 4, 100.0), [0.0, 200.0, 500.0, 900.0, 1200.0]);
    }

    #[test]
    fn the_page_being_read_stays_put_when_pages_above_it_or_the_zoom_change() {
        let before = page_tops(&HashMap::from([(3, [100, 200])]), 5, 100.0);
        let top = before[3] + 50.0;
        let place = place_at(&before, egui::Rangef::new(top, top + 80.0), |page| page == 3);
        assert_eq!(place, (3, 0.25));
        let sizes = HashMap::from([(0, [100, 900]), (1, [100, 700]), (3, [100, 200])]);
        let after = page_tops(&sizes, 5, 100.0);
        assert_eq!(offset_of(&after, place), after[3] + 50.0);
        let zoomed = page_tops(&sizes, 5, 50.0);
        assert_eq!(offset_of(&zoomed, place), zoomed[3] + 25.0);
    }

    #[test]
    fn a_page_loading_above_does_not_push_the_visible_one_away() {
        let mut sizes = HashMap::from([(1, [100, 300]), (2, [100, 300])]);
        let before = page_tops(&sizes, 3, 100.0);
        // The unread first page fills the top 40 px of the view.
        let top = before[1] - 40.0;
        let place = place_at(&before, egui::Rangef::new(top, top + 200.0), |page| {
            sizes.contains_key(&page)
        });
        sizes.insert(0, [100, 2000]);
        let after = page_tops(&sizes, 3, 100.0);
        assert!((after[1] - offset_of(&after, place) - 40.0).abs() < 0.1);
    }

    #[test]
    fn a_page_edge_belongs_to_the_page_below_and_positions_stay_in_range() {
        let tops = [0.0, 100.0, 200.0];
        let at = |top: f32| place_at(&tops, egui::Rangef::new(top, top + 50.0), |_| true);
        assert_eq!(at(0.0), (0, 0.0));
        assert_eq!(at(100.0), (1, 0.0));
        assert_eq!(at(260.0), (1, 1.0));
        assert_eq!(offset_of(&tops, (pages::LAST_PAGE, 0.0)), 100.0);
    }

    #[test]
    fn visible_pages_load_before_the_ones_ahead_and_behind() {
        let tops: Vec<f32> = (0..=10).map(|page| page as f32 * 100.0).collect();
        let view = egui::Rangef::new(410.0, 590.0);
        assert_eq!(pages_around(&tops, view, 0.0, 0.0), [4, 5]);
        assert_eq!(pages_around(&tops, view, 100.0, 200.0), [4, 5, 6, 3, 7]);
        // Opening a page puts the previous one right above the view.
        let opened = egui::Rangef::new(400.0, 590.0);
        assert_eq!(pages_around(&tops, opened, 50.0, 0.0), [4, 5, 3]);
    }
}
