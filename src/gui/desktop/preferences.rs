use super::*;
use settings::{AccentColor, CoverCorners, UiLanguage};

fn section(ui: &mut Ui, p: &Palette, name: &str) {
    ui.add_space(21.);
    ui.label(RichText::new(name).font(font_bold(16.)).color(p.primary));
    ui.add_space(8.);
    divider(ui, p);
}

fn row(ui: &mut Ui, p: &Palette, name: &str, control: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 46.),
        Layout::left_to_right(Align::Center),
        |ui| {
            text(ui, name, 15., p.on_surface);
            ui.with_layout(Layout::right_to_left(Align::Center), control);
        },
    );
}

pub(super) fn choices<T: Copy + Eq>(
    ui: &mut Ui,
    p: &Palette,
    selected: &mut T,
    options: &[(T, &str)],
) {
    let font = font_regular(14.);
    let widths: Vec<_> = options
        .iter()
        .map(|(_, name)| {
            (ui.painter()
                .layout_no_wrap(name.to_string(), font.clone(), p.on_surface)
                .size()
                .x
                + 24.)
                .max(41.)
        })
        .collect();
    let (bar, response) =
        ui.allocate_exact_size(vec2(widths.iter().sum::<f32>() + 6., 36.), Sense::hover());
    ui.painter().rect_filled(bar, 7., p.surface_high);
    let mut x = bar.left() + 3.;
    for (index, (&(value, label), w)) in options.iter().zip(widths).enumerate() {
        let rect = Rect::from_min_size(egui::pos2(x, bar.top() + 3.), vec2(w, 30.));
        let r = ui
            .interact(rect, response.id.with(index), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if r.clicked() {
            *selected = value;
        }
        let active = *selected == value;
        if active || r.hovered() {
            ui.painter().rect_filled(
                rect,
                5.,
                if active {
                    p.primary_container
                } else {
                    p.surface_highest
                },
            );
        }
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            font.clone(),
            if active { p.primary } else { p.on_surface },
        );
        x += w;
    }
}

fn switch(ui: &mut Ui, p: &Palette, name: &str, value: &mut bool, reduce: bool) {
    row(ui, p, name, |ui| {
        let (r, response) = ui.allocate_exact_size(vec2(41., 24.), Sense::click());
        if response
            .clone()
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            *value = !*value;
        }
        let t = if reduce {
            *value as u8 as f32
        } else {
            ui.ctx().animate_bool_with_time(response.id, *value, 0.12)
        };
        ui.painter()
            .rect_filled(r, 12., Palette::mix(p.outline, p.primary, t));
        ui.painter().circle_filled(
            r.left_center() + vec2(12. + 17. * t, 0.),
            8.5,
            Palette::mix(p.surface, p.on_primary, t),
        );
    });
}

fn appearance(ui: &mut Ui, p: &Palette, s: &mut AppSettings) {
    section(ui, p, tr("Arayüz", "Interface"));
    row(ui, p, tr("Düzen", "Layout"), |ui| {
        choices(
            ui,
            p,
            &mut s.desktop,
            &[
                (false, tr("Klasik", "Classic")),
                (true, tr("Masaüstü", "Desktop")),
            ],
        )
    });
    row(ui, p, tr("Tema", "Theme"), |ui| {
        let mut theme = (s.dark_theme, s.dark_theme && s.oled_black);
        choices(
            ui,
            p,
            &mut theme,
            &[
                ((false, false), tr("Açık", "Light")),
                ((true, false), tr("Koyu", "Dark")),
                ((true, true), "OLED"),
            ],
        );
        if theme.0 != s.dark_theme || theme.0 && theme.1 != s.oled_black {
            (s.dark_theme, s.oled_black) = theme;
        }
    });
    row(ui, p, crate::i18n::t("Vurgu rengi"), |ui| {
        ui.spacing_mut().item_spacing.x = 5.;
        for option in AccentColor::ALL.into_iter().rev() {
            let (r, response) = ui.allocate_exact_size(vec2(31., 32.), Sense::click());
            let color = Palette::accent_swatch(option);
            ui.painter().circle_filled(r.center(), 11., color);
            if option == s.accent {
                ui.painter()
                    .circle_stroke(r.center(), 14.5, egui::Stroke::new(1.8, p.primary));
                paint_icon(
                    ui.painter(),
                    Rect::from_center_size(r.center(), vec2(13., 13.)),
                    Icon::Check,
                    Color32::WHITE,
                    2.,
                );
            } else if response.hovered() {
                ui.painter()
                    .circle_stroke(r.center(), 14., egui::Stroke::new(1., color));
            }
            if response.on_hover_text(option.label()).clicked() {
                s.accent = option
            }
        }
    });
    row(ui, p, crate::i18n::t("Arayüz ölçeği"), |ui| {
        choices(
            ui,
            p,
            &mut s.ui_scale_percent,
            &[
                (90, "90%"),
                (100, "100%"),
                (110, "110%"),
                (120, "120%"),
                (130, "130%"),
            ],
        )
    });
    switch(
        ui,
        p,
        tr("Hareketi azalt", "Reduce motion"),
        &mut s.reduce_motion,
        true,
    );
    ui.add_enabled_ui(!s.reduce_motion, |ui| {
        switch(
            ui,
            p,
            tr(
                "Okumaya devam et bölümünü otomatik döndür",
                "Auto-rotate Continue reading",
            ),
            &mut s.auto_rotate_continue,
            s.reduce_motion,
        );
    });
    section(ui, p, tr("Kapaklar", "Covers"));
    row(ui, p, tr("Boyut", "Size"), |ui| {
        choices(
            ui,
            p,
            &mut s.compact_covers,
            &[
                (false, tr("Standart", "Standard")),
                (true, tr("Küçük", "Compact")),
            ],
        )
    });
    row(ui, p, tr("Köşeler", "Corners"), |ui| {
        choices(
            ui,
            p,
            &mut s.cover_corners,
            &CoverCorners::ALL.map(|v| (v, v.label())),
        )
    });
    switch(
        ui,
        p,
        tr(
            "Standart boyutta yazarları göster",
            "Show authors on standard covers",
        ),
        &mut s.show_authors,
        s.reduce_motion,
    );
    ui.add_space(14.);
    if m3_button(
        ui,
        p,
        ButtonKind::Text,
        tr("Görünümü sıfırla", "Reset appearance"),
        Some(Icon::Refresh),
        true,
    )
    .clicked()
    {
        let defaults = AppSettings::default();
        s.accent = defaults.accent;
        s.dark_theme = defaults.dark_theme;
        s.oled_black = defaults.oled_black;
        s.cover_corners = defaults.cover_corners;
        s.ui_scale_percent = defaults.ui_scale_percent;
        s.compact_covers = defaults.compact_covers;
        s.reduce_motion = defaults.reduce_motion;
        s.auto_rotate_continue = defaults.auto_rotate_continue;
        s.show_authors = defaults.show_authors;
    }
}

impl ReaderApp {
    pub(in crate::gui) fn desktop_settings(&mut self, ui: &mut Ui, ctx: &Context, p: &Palette) {
        let mut draft = self.settings.clone();
        draft.show_nsfw = self.show_nsfw;
        let width = ui.available_width().min(824.);
        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(
                vec2(width, ui.available_height()),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(width);
                    ui.add_space(12.);
                    ui.label(
                        RichText::new(crate::i18n::t("Ayarlar"))
                            .font(font_bold(26.))
                            .color(p.on_surface),
                    );
                    ui.add_space(13.);
                    ui.horizontal_wrapped(|ui| {
                        for (idx, label) in [
                            crate::i18n::t("Görünüm"),
                            tr("Diller", "Languages"),
                            crate::i18n::t("İndirilenler"),
                            tr("Kısayollar", "Shortcuts"),
                            tr("Dosyalar", "Files"),
                            tr("Çerezler", "Cookies"),
                            tr("Takip", "Tracking"),
                            tr("Yedekleme", "Backup"),
                        ]
                        .into_iter()
                        .enumerate()
                        .chain(cfg!(translation).then_some((
                            8,
                            tr(
                                "Konuşma Balonu / Panel Yakınlaştırma",
                                "Speech Bubble / Panel Zooming",
                            ),
                        )))
                        {
                            if tab(
                                ui,
                                p,
                                label,
                                self.desktop.preferences == idx,
                                draft.reduce_motion,
                            ) && idx != self.desktop.preferences
                            {
                                self.desktop.preferences = idx;
                                self.desktop.focus_files = None;
                                self.desktop.language_open = false;
                                self.key_capture = None;
                                self.desktop.pane_changed_at = ui.input(|i| i.time);
                            }
                        }
                    });
                    divider(ui, p);
                    fade(ui, self.desktop.pane_changed_at, draft.reduce_motion);
                    ScrollArea::vertical()
                        .id_salt(("desktop_settings", self.desktop.preferences))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.set_width(width - 14.);
                            ui.spacing_mut().item_spacing.y = 2.;
                            match self.desktop.preferences {
                                0 => appearance(ui, p, &mut draft),
                                1 => self.languages(ui, p, &mut draft),
                                2 => {
                                    section(ui, p, tr("Paralel indirme", "Parallel downloads"));
                                    row(
                                        ui,
                                        p,
                                        tr("Aynı anda indirilen bölümler", "Chapters at once"),
                                        |ui| {
                                            choices(
                                                ui,
                                                p,
                                                &mut draft.download_concurrency,
                                                &[
                                                    (1, "1"),
                                                    (2, "2"),
                                                    (3, "3"),
                                                    (4, "4"),
                                                    (6, "6"),
                                                    (8, "8"),
                                                ],
                                            )
                                        },
                                    );
                                    row(
                                        ui,
                                        p,
                                        tr("Dosya başına bağlantı", "Connections per file"),
                                        |ui| {
                                            choices(
                                                ui,
                                                p,
                                                &mut draft.download_connections,
                                                &[(1, "1"), (4, "4"), (8, "8"), (16, "16")],
                                            )
                                        },
                                    );
                                    text(
                                        ui,
                                        tr(
                                            "Sunucu desteklemiyorsa tek bağlantı kullanılır.",
                                            "Servers without range support use one connection.",
                                        ),
                                        13.,
                                        p.on_surface_variant,
                                    );
                                    section(ui, p, tr("İndirme klasörü", "Download folder"));
                                    ui.add_space(8.);
                                    self.folder_controls(ui, p);
                                }
                                3 => self.shortcuts(ui, p, &mut draft),
                                4 => self.local_files(ui, p),
                                5 => self.webview_settings(ui, ctx, p),
                                6 => {
                                    section(ui, p, tr("Takip", "Tracking"));
                                    ui.add_space(8.);
                                    self.tracking_settings(ui, ctx, p);
                                }
                                7 => {
                                    section(ui, p, tr("Yedekleme", "Backup"));
                                    ui.add_space(8.);
                                    self.backup_settings(ui, ctx, p);
                                }
                                #[cfg(translation)]
                                8 => {
                                    use crate::zoom::{BubbleStyle, Mode, Trigger};
                                    section(ui, p, tr("Yakınlaştırma", "Zooming"));
                                    row(ui, p, tr("Hedef", "Target"), |ui| {
                                        choices(
                                            ui,
                                            p,
                                            &mut draft.zoom.mode,
                                            &[
                                                (Mode::Bubble, tr("Konuşma Balonu", "Speech Bubble")),
                                                (Mode::Panel, tr("Panel", "Panel")),
                                            ],
                                        );
                                    });
                                    if draft.zoom.mode == Mode::Bubble {
                                        row(ui, p, tr("Balon stili", "Bubble style"), |ui| {
                                            choices(
                                                ui,
                                                p,
                                                &mut draft.zoom.bubble_style,
                                                &[
                                                    (BubbleStyle::Bubble, tr("Balon kesimi", "Cutout")),
                                                    (BubbleStyle::Card, tr("Çerçeveli kart", "Card")),
                                                ],
                                            );
                                        });
                                    }
                                    row(ui, p, tr("Etkinleştirme", "Activation"), |ui| {
                                        choices(
                                            ui,
                                            p,
                                            &mut draft.zoom.trigger,
                                            &[
                                                (Trigger::Hover, tr("Üzerine gel", "Hover")),
                                                (Trigger::Click, tr("Tıkla", "Click")),
                                            ],
                                        );
                                    });
                                    let help = if draft.zoom.trigger == Trigger::Click {
                                        tr(
                                            "Yakınlaştırmak için tıkla. Sonraki için sol, önceki için sağ tıkla. Boşluk kapatır.",
                                            "Click to zoom. Left-click for next, right-click for previous. Space closes zoom.",
                                        )
                                    } else {
                                        tr(
                                            "Yakınlaştırmak için üzerine gel. Kapatmak için imleci uzaklaştır.",
                                            "Hover to zoom. Move the pointer away to close.",
                                        )
                                    };
                                    text(ui, help, 13., p.on_surface_variant);
                                    section(ui, p, tr("Modeller (GitHub)", "Models (GitHub)"));
                                    ui.add_space(8.);
                                    self.zoom.models_ui(ui, ctx, p, &mut draft.zoom);
                                }
                                _ => self.local_files(ui, p),
                            }
                            ui.add_space(20.);
                        });
                },
            );
        });
        #[cfg(translation)]
        let translation_languages_changed = draft.translation_source
            != self.settings.translation_source
            || draft.translation_target != self.settings.translation_target;
        if draft != self.settings {
            if draft.show_nsfw != self.settings.show_nsfw {
                self.desktop.catalog_filter.content = None;
            }
            if draft.reading_languages() != self.settings.reading_languages() {
                self.desktop.catalog_filter.languages = None;
            }
            self.settings = draft;
            self.settings.save();
            #[cfg(translation)]
            if translation_languages_changed {
                self.cancel_stale_translation_jobs();
            }
            self.show_nsfw = self.settings.show_nsfw;
            self.dark_theme = self.settings.dark_theme;
            crate::i18n::set_language(self.settings.language);
            ui_theme::set_cover_corner_scale(self.settings.cover_corners.scale());
            ui_theme::apply_visuals(ctx, &self.pal());
            ctx.set_zoom_factor(self.settings.ui_scale_percent as f32 / 100.);
            ctx.request_repaint();
        }
    }

    fn languages(&mut self, ui: &mut Ui, p: &Palette, s: &mut AppSettings) {
        section(ui, p, tr("Uygulama", "Application"));
        row(ui, p, crate::i18n::t("Arayüz dili"), |ui| {
            choices(
                ui,
                p,
                &mut s.language,
                &UiLanguage::ALL.map(|lang| (lang, lang.native_name())),
            )
        });
        section(
            ui,
            p,
            tr("Kaynaklar ve uzantılar", "Sources and extensions"),
        );
        row(ui, p, tr("Okuma dilleri", "Reading languages"), |ui| {
            let mut selected = s.reading_languages();
            if language_select(
                ui,
                p,
                "settings",
                &mut selected,
                &mut self.desktop.language_open,
                || {
                    let mut counts = HashMap::new();
                    for source in &self.online_sources {
                        *counts
                            .entry(source.lang.trim().to_ascii_lowercase())
                            .or_default() += 1;
                    }
                    (self.online_sources.len(), counts)
                },
            ) {
                s.reading_languages = Some(selected);
            }
        });
        text(
            ui,
            tr(
                "Kenar çubuğu, arama ve katalog için geçerlidir.",
                "Applies to the sidebar, search and extension catalog.",
            ),
            13.,
            p.on_surface_variant,
        );
        ui.add_space(10.);
        switch(
            ui,
            p,
            crate::i18n::t("NSFW kaynaklarını göster"),
            &mut s.show_nsfw,
            s.reduce_motion,
        );
        #[cfg(translation)]
        {
            section(ui, p, tr("Çeviri", "Translation"));
            ui.add_space(8.);
            text(
                ui,
                tr(
                    "Sayfa çevirisi yalnızca indirilmiş bölümlerde kullanılabilir. Kaynak ve hedef dili seçin; okuyucudaki Çevir düğmesiyle sayfayı çevirin.",
                    "Page translation is available only for downloaded chapters. Pick source and target languages, then translate pages with the Translate button in the reader.",
                ),
                13.,
                p.on_surface_variant,
            );
            ui.add_space(10.);
            text(ui, tr("Kaynak dil", "Source language"), 15., p.on_surface);
            ui.add_space(6.);
            let mut source = s.translation_source.clone();
            ui.horizontal_wrapped(|ui| {
                for &code in crate::translation::SOURCE_LANGS {
                    if ui_theme::chip(
                        ui,
                        p,
                        crate::translation::language_label(code),
                        source == code,
                    )
                    .clicked()
                    {
                        source = code.to_string();
                    }
                    ui.add_space(4.);
                }
            });
            if source != s.translation_source && crate::translation::is_source_lang(&source) {
                s.translation_source = source;
            }
            ui.add_space(10.);
            text(ui, tr("Hedef dil", "Target language"), 15., p.on_surface);
            ui.add_space(6.);
            let mut target = s.translation_target.clone();
            ui.horizontal_wrapped(|ui| {
                for &code in crate::translation::TARGET_LANGS {
                    if ui_theme::chip(
                        ui,
                        p,
                        crate::translation::language_label(code),
                        target == code,
                    )
                    .clicked()
                    {
                        target = code.to_string();
                    }
                    ui.add_space(4.);
                }
            });
            if target != s.translation_target && crate::translation::is_target_lang(&target) {
                s.translation_target = target;
            }
            ui.add_space(10.);
            text(
                ui,
                tr(
                    "Çeviri için internet bağlantısı gerekir (Google çeviri). Modeller ilk kullanımda yüklenir.",
                    "Translation needs an internet connection (Google Translate). Models load on first use.",
                ),
                12.5,
                p.on_surface_variant,
            );
        }
    }

    fn shortcuts(&mut self, ui: &mut Ui, p: &Palette, s: &mut AppSettings) {
        section(ui, p, tr("Okuyucu", "Reader"));
        ui.add_space(8.);
        text(
            ui,
            tr(
                "Bir tuş seçin. Backspace siler, Esc iptal eder.",
                "Select a key to reassign it. Backspace clears it and Esc cancels.",
            ),
            14.,
            p.on_surface_variant,
        );
        ui.add_space(12.);
        for action in BindAction::ALL {
            row(ui, p, action.label(), |ui| {
                for slot in [1, 0] {
                    let active = self.key_capture == Some((action, slot));
                    let label = if active {
                        tr("Tuşa basın", "Press a key").to_owned()
                    } else {
                        s.key_bindings.slots[action.index()][slot]
                            .map(settings::key_label)
                            .unwrap_or_else(|| "—".into())
                    };
                    let (r, response) = ui.allocate_exact_size(vec2(110., 34.), Sense::click());
                    ui.painter().rect_filled(
                        r,
                        6.,
                        if active {
                            p.primary_container
                        } else if response.hovered() {
                            p.surface_highest
                        } else {
                            p.surface_high
                        },
                    );
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        label,
                        font_regular(14.),
                        if active { p.primary } else { p.on_surface },
                    );
                    if response.clicked() {
                        self.key_capture = Some((action, slot));
                    }
                }
            });
        }
        if s.key_bindings != KeyBindings::default()
            && m3_button(
                ui,
                p,
                ButtonKind::Text,
                crate::i18n::t("Varsayılan tuşlara dön"),
                Some(Icon::Refresh),
                true,
            )
            .clicked()
        {
            self.key_capture = None;
            s.key_bindings = KeyBindings::default();
        }
        section(ui, p, tr("Arama", "Search"));
        row(ui, p, tr("Arama alanına git", "Focus search field"), |ui| {
            text(ui, "Ctrl + F", 14., p.on_surface_variant)
        });
    }

    fn local_files(&mut self, ui: &mut Ui, p: &Palette) {
        section(ui, p, crate::i18n::t("Yerel kitaplık klasörü"));
        row(ui, p, &self.library.display().to_string(), |ui| {
            if m3_button(
                ui,
                p,
                ButtonKind::Tonal,
                tr("Tara", "Rescan"),
                Some(Icon::Refresh),
                true,
            )
            .clicked()
            {
                self.reload_library()
            }
        });
        if let Some(message) = &self.library_error {
            text(ui, message, 14., p.error)
        }
        section(ui, p, tr("Yerel kaynaklar", "Local sources"));
        ui.add_space(9.);
        let actions = ui.horizontal_wrapped(|ui| {
            for (mode, name, icon) in [
                (
                    LocalPickerMode::File,
                    crate::i18n::t("Yerel dosya ekle"),
                    Icon::File,
                ),
                (
                    LocalPickerMode::Folder,
                    crate::i18n::t("Klasör ekle"),
                    Icon::Folder,
                ),
            ] {
                if m3_button(ui, p, ButtonKind::Tonal, name, Some(icon), true).clicked() {
                    self.open_local_picker(mode)
                }
            }
        });
        if let Some(started) = self.desktop.focus_files {
            let elapsed = ui.input(|i| i.time) - started;
            if elapsed < 0.2 && !ui.clip_rect().contains_rect(actions.response.rect) {
                actions.response.scroll_to_me(Some(Align::Center));
            }
            if elapsed < 1.35 {
                let opacity = if self.settings.reduce_motion {
                    1.
                } else {
                    ((1.35 - elapsed) / 0.7).min(1.)
                };
                let color = Palette::alpha(p.primary, (opacity * 180.) as u8);
                ui.painter().rect_stroke(
                    actions.response.rect.expand(4.).intersect(ui.max_rect()),
                    10.,
                    egui::Stroke::new(1.5, color),
                );
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(if elapsed < 0.65 {
                        100
                    } else {
                        16
                    }));
            } else {
                self.desktop.focus_files = None;
            }
        }
        ui.add_space(12.);
        if self.local_paths.is_empty() {
            text(
                ui,
                crate::i18n::t("Henüz eklenen yerel dosya veya klasör yok."),
                14.,
                p.on_surface_variant,
            );
        }
        let mut remove = None;
        for (index, path) in self.local_paths.iter().enumerate() {
            let full = path.display().to_string();
            let short = ui_theme::ellipsize(
                ui.ctx(),
                &full,
                &font_regular(15.),
                ui.available_width() - 72.,
            );
            row(ui, p, &short, |ui| {
                if icon_button(ui, p, Icon::Close, crate::i18n::t("Kaldır"))
                    .on_hover_text(&full)
                    .clicked()
                {
                    remove = Some(index)
                }
            });
        }
        if let Some(index) = remove {
            self.remove_local_source(index)
        }
    }
}
