use super::*;

fn grid_size(available: f32, compact: bool) -> (usize, f32, f32) {
    let gap = if compact { 13. } else { 20. };
    let target = if compact { 125. } else { 171. };
    let cols = ((available + gap) / (target + gap)).round().max(1.) as usize;
    (cols, ((available + gap) / cols as f32 - gap).max(1.), gap)
}

pub(super) fn heading(
    ui: &mut Ui,
    p: &Palette,
    title: &str,
    query: &mut String,
    hint: &str,
) -> (egui::Response, bool) {
    let mut submit = false;
    ui.add_space(12.);
    let field = ui
        .horizontal(|ui| {
            let w = ui.available_width();
            let search_width = (w * 0.39).clamp(160., 360.);
            let font = font_bold(if w > 640. { 26. } else { 20. });
            let short =
                ui_theme::ellipsize(ui.ctx(), title, &font, (w - search_width - 38.).max(50.));
            ui.label(RichText::new(short).font(font).color(p.on_surface))
                .on_hover_text(title);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Text fields use left-to-right layout, even when aligned to the right.
                ui.allocate_ui_with_layout(
                    vec2(search_width, 42.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let hint = if search_width < 310. {
                            tr("Ara", "Search")
                        } else {
                            hint
                        };
                        let response = ui_theme::search_field(ui, p, query, hint, search_width);
                        submit = (response.has_focus() || response.lost_focus())
                            && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        response
                    },
                )
                .inner
            })
            .inner
        })
        .inner;
    ui.add_space(6.);
    (field, submit)
}

impl ReaderApp {
    pub(super) fn grid_controls(&mut self, ui: &mut Ui, p: &Palette) -> bool {
        let mut reload = false;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            reload = icon_button(ui, p, Icon::Refresh, crate::i18n::t("Yenile")).clicked();
            let dense = self.settings.compact_covers;
            let (r, res) = ui.allocate_exact_size(vec2(34., 34.), Sense::click());
            if res.hovered() {
                ui.painter().rect_filled(r, 6., p.surface_highest);
            }
            let count = if dense { 3 } else { 2 };
            let step = 18. / count as f32;
            for y in 0..count {
                for x in 0..count {
                    let rect = Rect::from_min_size(
                        r.min + vec2(8. + step * x as f32, 8. + step * y as f32),
                        vec2(step, step),
                    )
                    .shrink(1.);
                    ui.painter().rect_filled(rect, 1., p.on_surface_variant);
                }
            }
            if res
                .on_hover_text(tr("Kapak boyutunu değiştir", "Toggle cover size"))
                .clicked()
            {
                self.settings.compact_covers = !dense;
                self.settings.save();
            }
        });
        reload
    }

    pub(in crate::gui) fn desktop_source(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        p: &Palette,
        title: &str,
    ) {
        let (field, submit) = heading(
            ui,
            p,
            title,
            &mut self.online_query,
            tr("Kaynakta ara  ·  Ctrl+F", "Search this source  ·  Ctrl+F"),
        );
        let mut next = None;
        let mut refresh = false;
        ui.horizontal(|ui| {
            for (v, label) in [
                (BrowseView::Popular, tr("Popüler", "Popular")),
                (BrowseView::Latest, tr("Yeni", "Latest")),
            ] {
                if tab(
                    ui,
                    p,
                    label,
                    self.browse_view == v,
                    self.settings.reduce_motion,
                ) {
                    next = Some(v)
                }
            }
            self.webview_button(ui, ctx, p, true);
            refresh = self.grid_controls(ui, p);
            if refresh {
                next = Some(self.browse_view)
            }
        });
        divider(ui, p);
        ui.add_space(10.);
        if submit {
            next = Some(BrowseView::Search)
        }
        if next.is_some_and(|v| v != self.browse_view) {
            self.desktop.pane_changed_at = ui.input(|i| i.time);
        }
        fade(
            ui,
            self.desktop.pane_changed_at,
            self.settings.reduce_motion,
        );
        match next {
            Some(BrowseView::Popular) => {
                self.request_suggestions(ctx, SuggestKind::Popular, 1, refresh)
            }
            Some(BrowseView::Latest) => {
                self.request_suggestions(ctx, SuggestKind::Latest, 1, refresh)
            }
            Some(BrowseView::Search) if self.online_query.trim().is_empty() => {
                field.request_focus()
            }
            Some(BrowseView::Search) => self.start_online_search(ctx),
            None => {}
        }
        match self.browse_view {
            BrowseView::Search => self.browse_search_results_ui(ui, ctx, p),
            _ => self.browse_suggestions_ui(ui, ctx, p),
        }
    }

    pub(in crate::gui) fn desktop_grid(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        p: &Palette,
        shelf: Shelf,
    ) -> Option<usize> {
        let total = match shelf {
            Shelf::Library(ids, latest) => {
                if self.filter.trim().is_empty() {
                    self.continue_reading(ui, ctx, p, latest);
                }
                ids.len()
            }
            Shelf::Catalog(items, _) => items.len(),
        };
        let available = ui.available_width() - 8.;
        // Ease the old covers inward, swap layouts at the midpoint, then settle the new ones.
        // The scroll area only ever lays out one grid and loads only visible covers.
        let density = if self.settings.reduce_motion {
            self.settings.compact_covers as u8 as f32
        } else {
            ctx.animate_bool_with_time(ui.id().with("density"), self.settings.compact_covers, 0.19)
        };
        let compact = density >= 0.5;
        let transition = 1. - (2. * density - 1.).abs();
        ui.multiply_opacity(1. - 0.77 * transition);
        let (cols, width, gap) = grid_size(available, compact);
        let h = width * 1.42;
        let show_authors = self.settings.show_authors && !compact;
        let library = matches!(shelf, Shelf::Library(..));
        let row_h = h + if show_authors { 78. } else { 61. } + if library { 26. } else { 0. };
        let mut open = None;
        for row in 0..total.div_ceil(cols) {
            let (area, _) = ui.allocate_exact_size(vec2(available, row_h), Sense::hover());
            if !ui.is_rect_visible(area) {
                continue;
            }
            for n in row * cols..((row + 1) * cols).min(total) {
                let origin = area.min + vec2((n % cols) as f32 * (width + gap), 0.);
                let item = Rect::from_min_size(origin, vec2(width, row_h - 12.));
                let response = ui.interact(item, ui.id().with(("book", n)), Sense::click());
                let lift = if self.settings.reduce_motion {
                    0.
                } else {
                    ctx.animate_bool_with_time(response.id, response.hovered(), 0.13) * 4.
                };
                let cover = Rect::from_min_size(origin - vec2(0., lift), vec2(width, h))
                    .shrink2(vec2(width, h) * (0.04 * transition));
                let (key, texture, title, author) = match shelf {
                    Shelf::Library(ids, _) => {
                        let i = ids[n];
                        let tex = self.cover_texture(ctx, i);
                        let m = &self.mangas[i];
                        (i, tex, &m.name, &m.author)
                    }
                    Shelf::Catalog(items, source) => {
                        let book = &items[n];
                        (
                            n,
                            self.result_cover(ctx, source, book),
                            &book.title,
                            &book.author,
                        )
                    }
                };
                ui_theme::paint_cover(ui, p, cover, texture.as_ref(), title, 6.);
                let color = if response.hovered() {
                    p.primary
                } else {
                    p.on_surface
                };
                let font = font_medium(if compact {
                    13.
                } else if library {
                    15.
                } else {
                    14.
                });
                let mut at = origin + vec2(0., h + if library { 14. } else { 9. });
                for line in ui_theme::wrap_lines(ctx, title, &font, width, 2) {
                    ui.painter()
                        .text(at, Align2::LEFT_TOP, line, font.clone(), color);
                    at.y += 18.;
                }
                if show_authors && !author.is_empty() {
                    let font = font_regular(12.);
                    let line = ui_theme::ellipsize(ctx, author, &font, width);
                    ui.painter().text(
                        at + vec2(0., 3.),
                        Align2::LEFT_TOP,
                        line,
                        font,
                        p.on_surface_variant,
                    );
                }
                if let Shelf::Library(_, latest) = shelf {
                    if show_authors && !author.is_empty() {
                        at.y += 18.;
                    }
                    let mut meta =
                        crate::trf!("{} bölüm", "{} chapters", self.mangas[key].chapter_count);
                    if let Some((chapter, last)) = latest.get(&key) {
                        history::progress_line(
                            ui,
                            p,
                            Rect::from_min_size(
                                cover.left_bottom() + vec2(0., 5.),
                                vec2(width, 3.),
                            ),
                            last.page + 1,
                            last.total,
                        );
                        meta = if progress_is_completed(last) {
                            format!("{}  ·  {}", tr("Okundu", "Read"), chapter)
                        } else {
                            chapter.clone()
                        };
                    }
                    let font = font_regular(12.5);
                    ui.painter().text(
                        at + vec2(0., 5.),
                        Align2::LEFT_TOP,
                        ui_theme::ellipsize(ctx, &meta, &font, width),
                        font,
                        if latest.contains_key(&key) {
                            p.primary
                        } else {
                            p.on_surface_variant
                        },
                    );
                    if let Some(entry) = self
                        .online_library
                        .get(title)
                        .filter(|e| !e.new_chapters.is_empty())
                    {
                        let r = Rect::from_min_size(cover.min + vec2(6., 6.), vec2(37., 23.));
                        ui.painter().rect_filled(r, 4., p.primary);
                        ui.painter().text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            entry.new_chapters.len(),
                            font_bold(12.),
                            p.on_primary,
                        );
                    }
                }
                if response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(title)
                    .clicked()
                {
                    open = Some(key)
                }
            }
        }
        open
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn find_shortcut_focuses_search_even_if_modifier_released_in_same_frame() {
        let ctx = Context::default();
        ui_theme::install_fonts(&ctx);
        let p = palette(&AppSettings {
            desktop: true,
            ..AppSettings::default()
        });
        let mut query = String::new();
        let mut frame = |events| {
            let _ = ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        heading(ui, &p, "Library", &mut query, "Filter");
                    });
                },
            );
        };
        frame(vec![]);
        frame(vec![egui::Event::Key {
            key: egui::Key::F,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND | egui::Modifiers::CTRL,
        }]);
        frame(vec![egui::Event::Text("sample".into())]);
        assert_eq!(query, "sample");
    }

    #[test]
    fn grids_fit_without_horizontal_overflow() {
        for width in [135., 376., 816., 1300., 2400.] {
            for compact in [false, true] {
                let (n, w, gap) = grid_size(width, compact);
                assert!(n >= 1 && w > 0.);
                assert!((n as f32 * (w + gap) - gap - width).abs() < 0.01);
            }
            if width > 800. {
                assert!(grid_size(width, true).0 > grid_size(width, false).0)
            }
        }
    }
}
