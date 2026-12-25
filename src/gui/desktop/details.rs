use super::*;

// Preserve original indices so filtered chapter actions always address the right file.
fn chapter_indices<'a>(
    names: impl Iterator<Item = &'a str>,
    query: &str,
    oldest_first: bool,
    mut include: impl FnMut(&str) -> bool,
) -> Vec<usize> {
    let needle = query.trim().to_lowercase();
    let mut ids: Vec<_> = names
        .enumerate()
        .filter(|(_, name)| {
            (needle.is_empty() || name.to_lowercase().contains(&needle)) && include(name)
        })
        .map(|(idx, _)| idx)
        .collect();
    if !oldest_first {
        ids.reverse()
    }
    ids
}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Filter {
    #[default]
    All,
    Unread,
    Read,
    Downloaded,
}

#[derive(Default)]
pub(in crate::gui) struct ChapterList {
    query: String,
    filter: Filter,
    synopsis: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Start {
    First,
    Resume(usize, usize),
    Next(usize),
    Reread,
}

impl Start {
    fn target(self) -> (usize, usize) {
        match self {
            Self::First | Self::Reread => (0, 0),
            Self::Resume(i, page) => (i, page),
            Self::Next(i) => (i, 0),
        }
    }
}

// The primary action always follows reading order, independent of visible rows.
fn reading_start(progress: &[Option<&ProgressEntry>]) -> Start {
    let Some((i, entry)) = progress
        .iter()
        .enumerate()
        .filter_map(|(i, e)| e.map(|e| (i, e)))
        .max_by_key(|(_, e)| e.at)
    else {
        return Start::First;
    };
    if !progress_is_completed(entry) {
        return Start::Resume(i, entry.page);
    }
    for j in (i + 1..progress.len()).chain(0..i) {
        match progress[j] {
            Some(e) if progress_is_completed(e) => continue,
            Some(e) => return Start::Resume(j, e.page),
            None => return Start::Next(j),
        }
    }
    Start::Reread
}

fn chapter_title(name: &str) -> &str {
    // Webtoons sometimes repeats the same number, e.g. "Episode 7 (ch. 7)".
    if let Some((label, number)) = name.strip_suffix(')').and_then(|n| n.rsplit_once(" (ch. ")) {
        if !number.is_empty()
            && label.split_whitespace().last() == Some(number)
            && number.parse::<f64>().is_ok()
        {
            return label;
        }
    }
    name
}

// Keep long descriptions readable without pushing the actions or chapters off screen.
fn show_synopsis(ctx: &Context, p: &Palette, description: &str) -> bool {
    let screen = ctx.screen_rect();
    let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    egui::Area::new("synopsis_backdrop".into())
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (r, response) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(r, 0., Color32::from_black_alpha(152));
            close |= response.clicked();
        });
    egui::Area::new("synopsis_body".into())
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, vec2(0., 0.))
        .show(ctx, |ui| {
            egui::Frame::none()
                .fill(p.surface_container)
                .inner_margin(24.)
                .rounding(14.)
                .show(ui, |ui| {
                    ui.set_width(536.);
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(tr("Özet", "Synopsis"))
                                .font(font_bold(21.))
                                .color(p.on_surface),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            close |=
                                icon_button(ui, p, Icon::Close, tr("Kapat", "Close")).clicked();
                        });
                    });
                    ui.add_space(10.);
                    ScrollArea::vertical()
                        .max_height(screen.height() * 0.6)
                        .show(ui, |ui| {
                            let mut job = egui::text::LayoutJob::simple(
                                description.to_owned(),
                                font_regular(16.),
                                p.on_surface,
                                ui.available_width() - 10.,
                            );
                            job.sections[0].format.line_height = Some(24.);
                            ui.label(job);
                        });
                });
        });
    !close
}

impl ChapterList {
    fn toolbar(
        &mut self,
        ui: &mut Ui,
        p: &Palette,
        downloads: bool,
        oldest: &mut bool,
        reduce: bool,
    ) -> bool {
        let before = (self.filter, *oldest);
        let mut changed = false;
        ui.horizontal(|ui| {
            for (filter, label) in [
                (Filter::All, tr("Tüm bölümler", "All chapters")),
                (Filter::Unread, tr("Okunmamış", "Unread")),
                (Filter::Read, tr("Okundu", "Read")),
                (Filter::Downloaded, tr("İndirilen", "Downloaded")),
            ] {
                if filter == Filter::Downloaded && !downloads {
                    continue;
                }
                if tab(ui, p, label, self.filter == filter, reduce) {
                    self.filter = filter
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let order = if *oldest {
                    tr("Önce eski", "Oldest first")
                } else {
                    tr("Önce yeni", "Newest first")
                };
                let width = if ui.available_width() < 384. {
                    42.
                } else {
                    169.
                };
                options::panel(ui, p, Icon::Sort, order, false, width, 218., |ui| {
                    options::choices(
                        ui,
                        p,
                        tr("Sıralama", "Chapter order"),
                        oldest,
                        &[
                            (false, tr("Önce yeni", "Newest first")),
                            (true, tr("Önce eski", "Oldest first")),
                        ],
                        1,
                    );
                });
                if before.1 != *oldest {
                    ui.memory_mut(|m| m.close_popup());
                }
                let w = ui.available_width().min(296.) - 6.;
                ui.allocate_ui_with_layout(
                    vec2(w, 42.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        changed = ui_theme::search_field(
                            ui,
                            p,
                            &mut self.query,
                            if w < 220. {
                                tr("Ara", "Search")
                            } else {
                                tr("Bölüm ara", "Search chapters")
                            },
                            w,
                        )
                        .changed();
                    },
                );
            });
        });
        ui.add_space(4.);
        divider(ui, p);
        changed || before != (self.filter, *oldest)
    }

    fn summary(
        &mut self,
        ui: &mut Ui,
        p: &Palette,
        manga: &MangaUi,
        cover: Option<&egui::TextureHandle>,
        start: Start,
        finished: usize,
        loading: bool,
        saved: bool,
        actions: &mut DetailActions,
    ) {
        let chapters = manga.chapters.as_deref().unwrap_or_default();
        let can_read = !loading && !chapters.is_empty();
        let short = ui.available_height() < 525.;
        let h = if short {
            172.
        } else {
            (ui.available_height() * 0.36).clamp(218., 274.)
        };
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        let art = Rect::from_min_size(r.min, vec2(h / 1.42, h));
        ui_theme::paint_cover(ui, p, art, cover, &manga.name, 10.);
        let x = art.right() + if short { 20. } else { 28. };
        let width = r.right() - x;
        let at = |y| egui::pos2(x, r.top() + y);
        let title_size = if short || width < 520. { 25. } else { 32. };
        clipped(
            ui,
            at(title_size * 0.55),
            width,
            &manga.name,
            font_bold(title_size),
            p.on_surface,
        );
        let source = display_source_label(manga.source_label.trim_end_matches(" [APK]"));
        let byline = if manga.author.is_empty() {
            source
        } else {
            format!("{}   ·   {}", source, manga.author.replace(" ,", ","))
        };
        clipped(
            ui,
            at(title_size + 17.),
            width,
            &byline,
            font_regular(14.5),
            p.on_surface_variant,
        );
        let local = manga.path.to_string_lossy();
        let description = if manga.description.is_empty() {
            local.as_ref()
        } else {
            manga.description.trim()
        };
        let summary_y = title_size + if short { 32. } else { 40. };
        let lines = (((h - summary_y - 98.) / 19.).floor() as usize).min(4);
        if !description.is_empty() {
            let mut job = egui::text::LayoutJob::simple(
                description.to_owned(),
                font_regular(15.),
                p.on_surface,
                width.min(755.),
            );
            job.wrap.max_rows = lines.max(1);
            job.sections[0].format.line_height = Some(19.);
            let body = ui.painter().layout_job(job);
            let more = body.elided || lines == 0;
            let mut y = summary_y;
            if lines > 0 {
                y += body.size().y + 3.;
                ui.painter().galley(at(summary_y), body, p.on_surface);
            }
            if more {
                let label = if lines == 0 {
                    tr("Özet", "Synopsis")
                } else {
                    tr("Devamını göster", "Show more")
                };
                let link =
                    ui.painter()
                        .text(at(y), Align2::LEFT_TOP, label, font_medium(13.5), p.primary);
                if ui
                    .interact(link.expand(3.), ui.id().with("synopsis"), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    self.synopsis = true;
                }
            }
            if self.synopsis {
                self.synopsis = show_synopsis(ui.ctx(), p, description);
            }
        }
        if can_read || (loading && manga.chapter_count > 0) {
            let total = if loading {
                manga.chapter_count
            } else {
                chapters.len()
            };
            let status = if finished == 0 && start == Start::First {
                chapters_total_label(total)
            } else {
                crate::trf!(
                    "{total} bölümden {finished} okundu",
                    "{finished} of {total} chapters read"
                )
            };
            let label = ui.painter().text(
                at(h - 69.),
                Align2::LEFT_CENTER,
                status,
                font_medium(13.),
                p.on_surface_variant,
            );
            if finished > 0 {
                let bar = Rect::from_min_size(
                    label.right_center() + vec2(14., -2.),
                    vec2((r.right() - label.right() - 16.).min(220.), 4.),
                );
                history::progress_line(ui, p, bar, finished, total);
            }
        }
        let (i, page) = start.target();
        let chapter = chapters.get(i).map_or("", |c| chapter_title(&c.name));
        let label = match start {
            Start::First => tr("Okumaya başla", "Start reading").to_owned(),
            Start::Reread => tr("Yeniden oku", "Read again").to_owned(),
            Start::Resume(..) => crate::trf!("Devam et · {chapter}", "Continue · {chapter}"),
            Start::Next(_) => crate::trf!("Sıradaki · {chapter}", "Next · {chapter}"),
        };
        let mut buttons = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(at(h - 40.), r.max))
                .layout(Layout::left_to_right(Align::Center)),
        );
        let restart = matches!(start, Start::Resume(..) | Start::Next(_));
        let show_restart = restart && width > 604.;
        let max = width
            - if show_restart {
                401.
            } else if restart {
                310.
            } else {
                266.
            };
        let label = ui_theme::ellipsize(ui.ctx(), &label, &font_medium(14.), max.min(325.));
        if m3_button(
            &mut buttons,
            p,
            ButtonKind::Filled,
            &label,
            Some(Icon::Play),
            can_read,
        )
        .on_hover_text(chapter)
        .clicked()
        {
            actions.open = Some((i, page))
        }
        if saved {
            actions.remove = m3_button(
                &mut buttons,
                p,
                ButtonKind::Tonal,
                tr("Kitaplıkta", "In library"),
                Some(Icon::Check),
                true,
            )
            .on_hover_text(tr("Kitaplıktan çıkar", "Remove from library"))
            .clicked();
        } else {
            actions.add = m3_button(
                &mut buttons,
                p,
                ButtonKind::Tonal,
                tr("Kitaplığa ekle", "Add to library"),
                Some(Icon::Plus),
                true,
            )
            .clicked();
        }
        if restart {
            let reset = tr("Baştan oku", "Start over");
            let response = if show_restart {
                m3_button(&mut buttons, p, ButtonKind::Text, reset, None, true)
            } else {
                icon_button(&mut buttons, p, Icon::Refresh, reset)
            };
            if response.clicked() {
                actions.open = Some((0, 0))
            }
        }
    }
}

impl ReaderApp {
    pub(in crate::gui) fn desktop_details(&mut self, ui: &mut Ui, ctx: &Context, idx: usize) {
        #[cfg(translation)]
        self.ensure_manga_chapter_translations(idx);
        let p = self.pal();
        let cover = self.cover_texture(ctx, idx);
        let manga = &self.mangas[idx];
        let saved = self.manga_in_library(manga);
        let loading = self.online_loading_chapters == Some(idx);
        let chapters = manga.chapters.as_deref().unwrap_or_default();
        let online = manga
            .online_source
            .as_deref()
            .is_some_and(|id| !id.is_empty());
        let downloads: HashSet<_> = self
            .downloaded
            .keys()
            .filter(|(title, _)| title == &manga.name)
            .map(|(_, n)| n.as_str())
            .collect();
        let history: HashMap<_, _> = self
            .progress
            .entries
            .iter()
            .filter(|((title, _), e)| {
                title == &manga.name && progress_entry_is_started(e.page, e.total)
            })
            .map(|((_, name), e)| (name.as_str(), e))
            .collect();
        let progress: Vec<_> = chapters
            .iter()
            .map(|c| history.get(c.name.as_str()).copied())
            .collect();
        let finished = progress
            .iter()
            .flatten()
            .filter(|e| progress_is_completed(e))
            .count();
        let start = reading_start(&progress);
        let tracked = self.tracking.links.get(&manga.name).cloned();
        let mut actions = DetailActions::default();
        let mut track_clicked = false;
        let mut back = false;
        let mut retry = false;
        let rect = ui.available_rect_before_wrap();
        let mut ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect.shrink2(vec2(((rect.width() - 1100.) / 2.).max(0.), 0.))),
        );
        ui.horizontal(|ui| {
            let dest = match self.tab {
                Tab::Library => tr("Kitaplık", "Library"),
                Tab::Updates => tr("Güncellemeler", "Updates"),
                Tab::History => tr("Geçmiş", "History"),
                Tab::More | Tab::Browse => tr("Geri", "Back"),
            };
            back = m3_button(ui, &p, ButtonKind::Text, dest, Some(Icon::Back), true).clicked();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if online
                    && m3_button(
                        ui,
                        &p,
                        ButtonKind::Text,
                        tr("Bölümleri indir", "Download chapters"),
                        Some(Icon::Download),
                        !loading && !chapters.is_empty(),
                    )
                    .clicked()
                {
                    self.batch_dialog = Some(idx);
                    self.batch_confirm = None;
                }
                let (track_label, track_icon, track_kind) = if let Some(link) = &tracked {
                    (
                        crate::trf!("Takip: {}", "Tracking: {}", link.service.label()),
                        Icon::BookmarkFilled,
                        ButtonKind::Tonal,
                    )
                } else {
                    (
                        tr("Takip et", "Track").to_owned(),
                        Icon::Bookmark,
                        ButtonKind::Outlined,
                    )
                };
                if m3_button(ui, &p, track_kind, &track_label, Some(track_icon), true).clicked() {
                    track_clicked = true;
                }
                if !downloads.is_empty() {
                    actions.delete_all = m3_button(
                        ui,
                        &p,
                        ButtonKind::Text,
                        tr("İndirilenleri sil", "Delete downloads"),
                        Some(Icon::Trash),
                        true,
                    )
                    .clicked();
                }
            });
        });
        if back {
            self.close_details(ctx);
            return;
        }
        let list = &mut self.desktop.chapters;
        ui.add_space(10.);
        list.summary(
            &mut ui,
            &p,
            manga,
            cover.as_ref(),
            start,
            finished,
            loading,
            saved,
            &mut actions,
        );
        ui.add_space(if ui.available_height() < 270. {
            10.
        } else {
            22.
        });
        let choosing_order = ui.memory(|m| m.any_popup_open());
        let reset = list.toolbar(
            &mut ui,
            &p,
            online || !downloads.is_empty() || list.filter == Filter::Downloaded,
            &mut self.desktop.oldest_first,
            self.settings.reduce_motion,
        );
        if loading {
            ui.horizontal(|ui| {
                ui.spinner();
                text(
                    ui,
                    tr("Bölümler yükleniyor…", "Loading chapters…"),
                    14.,
                    p.on_surface_variant,
                );
            });
        } else {
            if let Some(error) = &self.page_error {
                ui.add_space(8.);
                text(&mut ui, error, 14., p.error);
                if online && chapters.is_empty() {
                    retry = m3_button(
                        &mut ui,
                        &p,
                        ButtonKind::Tonal,
                        tr("Tekrar dene", "Retry"),
                        Some(Icon::Refresh),
                        true,
                    )
                    .clicked();
                }
            }
            let ids = chapter_indices(
                chapters.iter().map(|c| c.name.as_str()),
                &list.query,
                self.desktop.oldest_first,
                |name| match list.filter {
                    Filter::All => true,
                    Filter::Read | Filter::Unread => {
                        history.get(name).is_some_and(|e| progress_is_completed(e))
                            == (list.filter == Filter::Read)
                    }
                    Filter::Downloaded => downloads.contains(name),
                },
            );
            if ids.is_empty() && self.page_error.is_none() {
                ui.add_space(18.);
                ui.vertical_centered(|ui| {
                    let msg = if chapters.is_empty() {
                        tr("Bölüm yok", "No chapters available")
                    } else if list.query.trim().is_empty() && list.filter == Filter::Downloaded {
                        tr("İndirilmiş bölüm yok", "No downloaded chapters")
                    } else {
                        tr("Eşleşme yok", "No matching chapters")
                    };
                    text(ui, msg, 15., p.on_surface_variant);
                    if !chapters.is_empty()
                        && m3_button(
                            ui,
                            &p,
                            ButtonKind::Text,
                            tr("Tüm bölümler", "Show all chapters"),
                            None,
                            true,
                        )
                        .clicked()
                    {
                        list.query.clear();
                        list.filter = Filter::All;
                    }
                });
            }
            let mut scroll = ScrollArea::vertical()
                .id_salt(("chapters", idx, &manga.name))
                .auto_shrink([false, false]);
            if reset {
                scroll = scroll.vertical_scroll_offset(0.)
            }
            ui.spacing_mut().item_spacing.y = 0.;
            scroll.show_rows(&mut ui, ROW_HEIGHT, ids.len(), |ui, range| {
                for &i in &ids[range] {
                    let chapter = &chapters[i];
                    #[cfg(translation)]
                    let translation = self.chapter_translation_info_for(manga, chapter);
                    #[cfg(not(translation))]
                    let translation = None;
                    let (open, action) = chapter_row(
                        ui,
                        &p,
                        chapter,
                        progress[i],
                        self.loading_pages == Some((idx, i)),
                        i,
                        self.chapter_download_state(manga, chapter),
                        translation,
                    );
                    if choosing_order {
                        continue;
                    }
                    match action {
                        Some(ChapterRowAction::Download) => actions.download = Some(i),
                        Some(ChapterRowAction::Delete) => actions.delete = Some(i),
                        Some(ChapterRowAction::Translate) => actions.translate = Some(i),
                        Some(ChapterRowAction::DeleteTranslation) => {
                            actions.delete_translation = Some(i)
                        }
                        None => {}
                    }
                    if open {
                        actions.open = Some((
                            i,
                            progress[i]
                                .filter(|e| !progress_is_completed(e))
                                .map_or(0, |e| e.page),
                        ))
                    }
                }
            });
        }
        if retry {
            self.page_error = None;
            self.mangas[idx].chapters = None;
            self.ensure_online_chapters(ctx, idx);
        }
        self.finish_details(ctx, idx, actions);
        if track_clicked {
            self.open_tracking_dialog(idx);
        }
    }
}

pub(in crate::gui) const ROW_HEIGHT: f32 = 48.;

pub(in crate::gui) fn chapter_content(
    ui: &Ui,
    p: &Palette,
    rect: Rect,
    chapter: &ChapterUi,
    entry: Option<&ProgressEntry>,
    loading: bool,
    download: Option<DownloadUiState>,
    translation: Option<ChapterTranslationInfo>,
    response: &egui::Response,
) {
    let pen = ui.painter();
    let complete = entry.is_some_and(progress_is_completed);
    let partial = entry.filter(|_| !complete);
    let active = response.hovered() || response.has_focus();
    let y = rect.center().y;
    let leading = Rect::from_center_size(rect.left_center() + vec2(20., 0.), vec2(19., 19.));
    if active || partial.is_some() {
        paint_icon(pen, leading, Icon::Play, p.primary, 2.);
    } else if complete {
        paint_icon(pen, leading, Icon::Check, p.on_surface_variant, 2.);
    } else {
        pen.circle_filled(leading.center(), 3.5, p.primary);
    }
    let mut right = rect.right() - 12.;
    let mut label = |s: &str, color| {
        let r = pen.text(
            egui::pos2(right, y),
            Align2::RIGHT_CENTER,
            s,
            font_regular(13.5),
            color,
        );
        right = r.left() - 22.;
    };
    match download {
        Some(DownloadUiState::Done) => label(tr("İndirildi", "Downloaded"), p.primary),
        Some(DownloadUiState::Queued) => label(tr("Sırada", "Queued"), p.on_surface_variant),
        Some(DownloadUiState::Failed) => label(tr("Tekrar dene", "Retry"), p.error),
        Some(DownloadUiState::Downloading(..)) => {
            label(tr("İndiriliyor", "Downloading"), p.primary)
        }
        _ => {}
    }
    if let Some(info) = translation.filter(|info| {
        info.total > 0 && (info.translated > 0 || info.active || info.failed > 0)
    }) {
        let text = if info.failed > 0 {
            crate::trf!(
                "{}/{} çevrildi · {} kaldı · {} hata",
                "{}/{} translated · {} left · {} failed",
                info.translated,
                info.total,
                info.remaining(),
                info.failed
            )
        } else {
            crate::trf!(
                "{}/{} çevrildi · {} kaldı",
                "{}/{} translated · {} left",
                info.translated,
                info.total,
                info.remaining()
            )
        };
        label(&text, p.on_surface_variant);
    }
    if loading {
        label(tr("Yükleniyor…", "Loading…"), p.primary)
    } else if chapter.error.is_some() {
        label(crate::i18n::t("okunamıyor"), p.error)
    } else if chapter.pages_loaded && chapter.pages.is_empty() {
        label(crate::i18n::t("sayfa yok"), p.error)
    } else if let Some(e) = partial {
        label(
            &crate::trf!("Sayfa {} / {}", "Page {} / {}", e.page + 1, e.total),
            p.primary,
        );
        if right - rect.left() > 372. {
            right -= 88.;
            history::progress_line(
                ui,
                p,
                Rect::from_min_size(egui::pos2(right, y - 2.), vec2(96., 4.)),
                e.page + 1,
                e.total,
            );
            right -= 16.;
        }
    } else if complete {
        label(tr("Okundu", "Read"), p.on_surface_variant)
    } else if chapter.pages_loaded {
        label(
            &crate::trf!("{} sayfa", "{} pages", chapter.pages.len()),
            p.on_surface_variant,
        )
    }
    let title = chapter_title(&chapter.name);
    let font = if complete {
        font_regular(15.)
    } else {
        font_medium(15.)
    };
    let color = if active || partial.is_some() {
        p.primary
    } else if complete {
        p.on_surface_variant
    } else {
        p.on_surface
    };
    let shown = ui_theme::ellipsize(ui.ctx(), title, &font, (right - rect.left() - 42.).max(16.));
    if shown != title || chapter.error.is_some() {
        response
            .clone()
            .on_hover_text(chapter.error.as_ref().unwrap_or(&chapter.name));
    }
    pen.text(
        rect.left_center() + vec2(42., 0.),
        Align2::LEFT_CENTER,
        shown,
        font,
        color,
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filtering_and_reordering_keep_chapter_identity() {
        let titles = ["Vol 1", "Extra", "Vol 2", "Vol 3"];
        let visible = chapter_indices(titles.into_iter(), " vOL ", false, |name| name != "Vol 2");
        assert_eq!(visible, [3, 0]);
        assert_eq!(
            chapter_indices(titles.into_iter(), "vol", true, |_| true),
            [0, 2, 3]
        );
    }

    #[test]
    fn primary_action_follows_progress_even_when_reading_out_of_order() {
        let done = ProgressEntry {
            page: 11,
            total: 12,
            at: 20,
        };
        let partial = ProgressEntry {
            page: 3,
            total: 12,
            at: 30,
        };
        let earlier = ProgressEntry { at: 10, ..done };
        assert_eq!(reading_start(&[None, None]), Start::First);
        assert_eq!(
            reading_start(&[Some(&done), Some(&partial), None]),
            Start::Resume(1, 3)
        );
        assert_eq!(
            reading_start(&[Some(&done), Some(&earlier), None]),
            Start::Next(2)
        );
        assert_eq!(
            reading_start(&[Some(&earlier), None, Some(&done)]),
            Start::Next(1)
        );
        assert_eq!(
            reading_start(&[Some(&partial), Some(&ProgressEntry { at: 40, ..done })]),
            Start::Resume(0, 3)
        );
        assert_eq!(reading_start(&[Some(&earlier), Some(&done)]), Start::Reread);
    }

    #[test]
    fn retains_distinct_episode_and_chapter_numbers() {
        assert_eq!(chapter_title("Episode 7 (ch. 7)"), "Episode 7");
        for name in [
            "Special (ch. 0)",
            "Episode 17 (ch. 7)",
            "Episode 1 (ch. 1.5)",
            "Intro",
        ] {
            assert_eq!(chapter_title(name), name);
        }
    }

    #[test]
    fn find_shortcut_filters_chapters_in_the_toolbar() {
        let ctx = Context::default();
        ui_theme::install_fonts(&ctx);
        let p = palette(&AppSettings {
            desktop: true,
            ..Default::default()
        });
        let mut list = ChapterList::default();
        let mut oldest = false;
        let mut frame = |events| {
            let _ = ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        list.toolbar(ui, &p, true, &mut oldest, true);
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
        frame(vec![egui::Event::Text("52".into())]);
        assert_eq!(list.query, "52");
    }
}
