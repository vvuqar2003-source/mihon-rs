use super::*;

impl ReaderApp {
    pub(in crate::gui) fn desktop_reader_header(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        p: &Palette,
    ) {
        #[cfg(translation)]
        let translation_state = self.reader_translation_ui_state();
        #[cfg(translation)]
        let mut translation_clicks = ReaderTranslationUiClicks::default();
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 54.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add_space(10.);
                if icon_button(ui, p, Icon::Back, tr("Bölümlere dön", "Back to chapters")).clicked()
                {
                    self.reader_open = false;
                    self.desktop.reader_settings_open = false;
                    let title = self
                        .selected_manga
                        .map(|i| format!("{} | Mikeyomi", self.mangas[i].name))
                        .unwrap_or_else(|| "Mikeyomi".to_owned());
                    ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
                }
                let Some(m) = self.selected_manga.and_then(|idx| self.mangas.get(idx)) else {
                    return;
                };
                let font = font_medium(16.);
                let chapter = self.chapter().map_or("", |c| c.name.as_str());
                #[cfg(translation)]
                let mut reserved = 300.0;
                #[cfg(translation)]
                {
                    if translation_state.info.is_some_and(|info| info.total > 0) {
                        reserved += 260.0;
                    }
                    if translation_state.available {
                        reserved += 120.0;
                    }
                    if translation_state.running {
                        reserved += 70.0;
                    }
                    if translation_state.can_delete {
                        reserved += 46.0;
                    }
                }
                #[cfg(not(translation))]
                let reserved = 290.0;
                let label = ui_theme::ellipsize(
                    ctx,
                    &format!("{}   /   {chapter}", m.name),
                    &font,
                    (ui.available_width() - reserved).max(120.),
                );
                ui.label(RichText::new(label).font(font).color(p.on_surface));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(12.);
                    let gear = icon_button(
                        ui,
                        p,
                        Icon::Settings,
                        tr("Okuyucu ayarları", "Reader settings"),
                    );
                    if self.desktop.reader_settings_open {
                        ui.painter().circle_stroke(
                            gear.rect.center(),
                            15.,
                            egui::Stroke::new(1.5, p.primary),
                        );
                    }
                    if gear.clicked() {
                        self.desktop.reader_settings_open = !self.desktop.reader_settings_open;
                    }
                    ui.add_space(4.);
                    for (mode, name) in [
                        (ReadingMode::Webtoon, "Webtoon"),
                        (ReadingMode::Rtl, "RTL"),
                        (ReadingMode::Ltr, "LTR"),
                    ] {
                        if tab(
                            ui,
                            p,
                            name,
                            self.reading_mode == mode,
                            self.settings.reduce_motion,
                        ) {
                            self.set_reading_mode(ctx, mode)
                        }
                    }
                    #[cfg(translation)]
                    {
                        let clicks = reader_translation_controls_ui(ui, p, translation_state);
                        if clicks.toggle {
                            translation_clicks.toggle = true;
                        }
                        if clicks.cancel {
                            translation_clicks.cancel = true;
                        }
                        if clicks.delete {
                            translation_clicks.delete = true;
                        }
                    }
                });
            },
        );
        #[cfg(translation)]
        self.apply_reader_translation_clicks(ctx, translation_clicks);
    }

    pub(in crate::gui) fn desktop_reader_tools(&mut self, ui: &mut Ui, ctx: &Context, p: &Palette) {
        let Some(idx) = self.selected_chapter else {
            return;
        };
        let count = self
            .selected_manga
            .and_then(|i| self.mangas.get(i)?.chapters.as_ref())
            .map_or(0, Vec::len);
        let total = self.chapter().map_or(0, |c| c.pages.len());
        let mut jump = 0;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 50.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add_space(8.);
                if m3_button(
                    ui,
                    p,
                    ButtonKind::Text,
                    tr("Önceki", "Previous"),
                    Some(Icon::Back),
                    idx > 0,
                )
                .clicked()
                {
                    jump = -1
                }
                if self.reading_mode == ReadingMode::Webtoon {
                    for (label, delta) in [("−", -0.1), ("+", 0.1)] {
                        if m3_button(ui, p, ButtonKind::Outlined, label, None, true).clicked() {
                            self.webtoon_zoom_by(delta)
                        }
                    }
                    text(
                        ui,
                        &format!("{:.0}%", self.webtoon_zoom * 100.),
                        14.,
                        p.on_surface,
                    );
                    if total > 0 {
                        let current = (self.webtoon_focus + 1).min(total);
                        let page_label = format!("{current} / {total}");
                        let response = ui_theme::chip(ui, p, &page_label, false);
                        let response =
                            response.on_hover_text(tr("Sayfaya git", "Go to page"));
                        if response.clicked() {
                            let page = self.reader_current_page_index().min(total - 1);
                            self.page_picker_open = true;
                            self.page_picker_page = page;
                            self.page_picker_input = (page + 1).to_string();
                        }
                    }
                } else {
                    if total > 0 {
                        let mut value = self.page + 1;
                        ui.spacing_mut().slider_width = (ui.available_width() - 400.).max(48.);
                        if ui
                            .add(egui::Slider::new(&mut value, 1..=total).show_value(false))
                            .changed()
                        {
                            self.show_page(ctx, value - 1)
                        }
                        let page_label = format!("{} / {total}", value);
                        let response = ui_theme::chip(ui, p, &page_label, false);
                        if response
                            .on_hover_text(tr("Sayfaya git", "Go to page"))
                            .clicked()
                        {
                            let page = self.page.min(total - 1);
                            self.page_picker_open = true;
                            self.page_picker_page = page;
                            self.page_picker_input = (page + 1).to_string();
                        }
                    }
                    if tab(
                        ui,
                        p,
                        tr("Genişliğe sığdır", "Fit width"),
                        self.fit_width,
                        self.settings.reduce_motion,
                    ) {
                        self.fit_width = !self.fit_width;
                        self.settings.fit_width = self.fit_width;
                        self.settings.save();
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(8.);
                    if m3_button(
                        ui,
                        p,
                        ButtonKind::Text,
                        tr("Sonraki", "Next"),
                        Some(Icon::ArrowRight),
                        idx + 1 < count,
                    )
                    .clicked()
                    {
                        jump = 1
                    }
                });
            },
        );
        if jump != 0 {
            self.jump_chapter(ctx, jump)
        }
    }

    pub(in crate::gui) fn desktop_reader_mini_settings(&mut self, ctx: &Context, p: &Palette) {
        if !self.desktop.reader_settings_open {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.desktop.reader_settings_open = false;
            return;
        }
        let mut draft = self.settings.clone();
        let area_resp = egui::Area::new(egui::Id::new("reader_mini_settings_popover"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_TOP, vec2(-12., 60.))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(p.surface_container)
                    .stroke(egui::Stroke::new(1.0, p.outline_variant))
                    .rounding(egui::Rounding::same(14.0))
                    .inner_margin(egui::Margin::same(14.0))
                    .shadow(egui::epaint::Shadow {
                        offset: vec2(0., 6.),
                        blur: 18.,
                        spread: 0.,
                        color: egui::Color32::from_black_alpha(120),
                    })
                    .show(ui, |ui| {
                        ui.set_width(276.);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr("Okuyucu ayarları", "Reader settings"))
                                    .font(font_bold(14.5))
                                    .color(p.on_surface),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if icon_button(ui, p, Icon::Close, tr("Kapat", "Close")).clicked() {
                                    self.desktop.reader_settings_open = false;
                                }
                            });
                        });
                        ui.add_space(6.);
                        divider(ui, p);
                        ui.add_space(8.);

                        #[cfg(translation)]
                        {
                            use crate::zoom::{BubbleStyle, Mode, Trigger};
                            ui.label(
                                RichText::new(tr(
                                    "Konuşma Balonu / Panel Yakınlaştırma",
                                    "Bubble / Panel Zoom",
                                ))
                                .font(font_bold(13.5))
                                .color(p.primary),
                            );
                            ui.add_space(6.);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(tr("Hedef", "Target"))
                                        .font(font_regular(12.5))
                                        .color(p.on_surface_variant),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    super::preferences::choices(
                                        ui,
                                        p,
                                        &mut draft.zoom.mode,
                                        &[
                                            (Mode::Panel, tr("Panel", "Panel")),
                                            (Mode::Bubble, tr("Balon", "Bubble")),
                                        ],
                                    );
                                });
                            });
                            if draft.zoom.mode == Mode::Bubble {
                                ui.add_space(4.);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(tr("Stil", "Style"))
                                            .font(font_regular(12.5))
                                            .color(p.on_surface_variant),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        super::preferences::choices(
                                            ui,
                                            p,
                                            &mut draft.zoom.bubble_style,
                                            &[
                                                (BubbleStyle::Card, tr("Kart", "Card")),
                                                (BubbleStyle::Bubble, tr("Kesim", "Cutout")),
                                            ],
                                        );
                                    });
                                });
                            }
                            ui.add_space(4.);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(tr("Tetik", "Trigger"))
                                        .font(font_regular(12.5))
                                        .color(p.on_surface_variant),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    super::preferences::choices(
                                        ui,
                                        p,
                                        &mut draft.zoom.trigger,
                                        &[
                                            (Trigger::Click, tr("Tıkla", "Click")),
                                            (Trigger::Hover, tr("Üzerinde", "Hover")),
                                        ],
                                    );
                                });
                            });
                            ui.add_space(8.);
                            divider(ui, p);
                            ui.add_space(8.);
                        }

                        ui.label(
                            RichText::new(tr("Okuma", "Reading"))
                                .font(font_bold(13.5))
                                .color(p.primary),
                        );
                        ui.add_space(6.);
                        let mut mode = self.reading_mode;
                        ui.horizontal(|ui| {
                            super::preferences::choices(
                                ui,
                                p,
                                &mut mode,
                                &[
                                    (ReadingMode::Ltr, "LTR"),
                                    (ReadingMode::Rtl, "RTL"),
                                    (ReadingMode::Webtoon, "Webtoon"),
                                ],
                            );
                        });
                        if mode != self.reading_mode {
                            self.set_reading_mode(ctx, mode);
                        }
                        if self.reading_mode != ReadingMode::Webtoon {
                            ui.add_space(6.);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(tr("Genişliğe sığdır", "Fit width"))
                                        .font(font_regular(12.5))
                                        .color(p.on_surface),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let mut fw = self.fit_width;
                                    let (r, resp) = ui
                                        .allocate_exact_size(egui::vec2(38., 22.), Sense::click());
                                    if resp
                                        .clone()
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        fw = !fw;
                                        self.fit_width = fw;
                                        draft.fit_width = fw;
                                    }
                                    let t = ui.ctx().animate_bool_with_time(resp.id, fw, 0.12);
                                    ui.painter()
                                        .rect_filled(r, 11., Palette::mix(p.outline, p.primary, t));
                                    ui.painter().circle_filled(
                                        r.left_center() + egui::vec2(11. + 16. * t, 0.),
                                        7.5,
                                        Palette::mix(p.surface, p.on_primary, t),
                                    );
                                });
                            });
                        }
                        ui.add_space(6.);
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr("Çubukları gizle (H)", "Hide bars (H)"))
                                    .font(font_regular(12.5))
                                    .color(p.on_surface),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if m3_button(
                                    ui,
                                    p,
                                    ButtonKind::Outlined,
                                    tr("Gizle", "Hide"),
                                    None,
                                    true,
                                )
                                .clicked()
                                {
                                    self.reader_bars_hidden = true;
                                    self.desktop.reader_settings_open = false;
                                }
                            });
                        });
                    });
            });

        // Close on click outside popover (below the top header so the gear click toggles normally)
        let outside_click = ctx.input(|i| {
            i.pointer.primary_clicked()
                && i.pointer.interact_pos().is_some_and(|pos| {
                    pos.y > 54.0 && !area_resp.response.rect.contains(pos)
                })
        });
        if outside_click {
            self.desktop.reader_settings_open = false;
        }

        if draft != self.settings {
            self.settings = draft;
            self.settings.save();
            ctx.request_repaint();
        }
    }
}
