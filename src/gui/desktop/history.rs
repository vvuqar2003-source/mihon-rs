use super::*;
use chrono::{DateTime, Local, NaiveDate};
use egui::UiBuilder;
use settings::HistoryGrouping;

#[derive(Default, Clone, Copy, PartialEq)]
pub(super) enum HistoryView {
    #[default]
    All,
    Reading,
    Finished,
}

struct Reading<'a> {
    title: &'a str,
    chapter: &'a str,
    entry: &'a ProgressEntry,
}

fn recent_chapters<'a>(progress: &'a Progress, query: &str, view: HistoryView) -> Vec<Reading<'a>> {
    let query = query.trim().to_lowercase();
    let mut rows: Vec<_> = progress
        .entries
        .iter()
        .filter(|((name, chapter), entry)| {
            (view == HistoryView::All
                || progress_is_completed(entry) == (view == HistoryView::Finished))
                && (query.is_empty()
                    || name.to_lowercase().contains(&query)
                    || chapter.to_lowercase().contains(&query))
        })
        .map(|((title, chapter), entry)| Reading {
            title,
            chapter,
            entry,
        })
        .collect();
    rows.sort_unstable_by_key(|row| (std::cmp::Reverse(row.entry.at), row.title, row.chapter));
    rows
}

const PREVIEW: usize = 4;

#[derive(Clone, Copy, PartialEq, Default)]
pub(super) enum Expansion {
    Closed,
    #[default]
    Recent,
    Full,
}

impl Expansion {
    fn visible(self, total: usize) -> usize {
        match self {
            Self::Closed => 0,
            Self::Recent => total.min(PREVIEW),
            Self::Full => total,
        }
    }
}

fn local_time(at: u64) -> Option<DateTime<Local>> {
    if at == 0 {
        return None;
    }
    DateTime::from_timestamp_millis(at.try_into().ok()?).map(|dt| dt.with_timezone(&Local))
}

// Input is already newest first. Preserve both first-seen group order and chapter order.
fn groups(rows: Vec<Reading<'_>>, grouping: HistoryGrouping) -> Vec<Vec<Reading<'_>>> {
    if grouping == HistoryGrouping::None {
        return vec![rows];
    }
    let mut by_title = HashMap::new();
    let mut sections: Vec<Vec<Reading<'_>>> = Vec::new();
    let mut last_day = None;
    for row in rows {
        let index = if grouping == HistoryGrouping::Title {
            *by_title.entry(row.title).or_insert(sections.len())
        } else {
            let day = local_time(row.entry.at).map(|dt| dt.date_naive());
            let new_day = last_day != day || sections.is_empty();
            last_day = day;
            if new_day {
                sections.len()
            } else {
                sections.len() - 1
            }
        };
        if index == sections.len() {
            sections.push(Vec::new());
        }
        sections[index].push(row);
    }
    sections
}

fn day_name(at: u64, today: NaiveDate) -> String {
    let Some(dt) = local_time(at) else {
        return tr("Bilinmeyen tarih", "Unknown date").into();
    };
    let day = dt.date_naive();
    let date = day.format(tr("%d.%m.%Y", "%-d %B %Y")).to_string();
    if day == today {
        format!("{}   ·   {date}", tr("Bugün", "Today"))
    } else if Some(day) == today.pred_opt() {
        format!("{}   ·   {date}", tr("Dün", "Yesterday"))
    } else {
        date
    }
}

fn age(now: u64, at: u64) -> String {
    if at == 0 {
        return "—".into();
    }
    let days = now.saturating_sub(at) / 86_400_000;
    if days >= 60 {
        crate::trf!("{} ay önce", "{} months ago", days / 30)
    } else {
        format_ago(now, at)
    }
}

mod rows;
use rows::{chapter_row, title_heading, Action};

pub(super) fn progress_line(ui: &Ui, p: &Palette, r: Rect, shown: usize, total: usize) {
    let fraction = shown as f32 / total.max(1) as f32;
    ui.painter().rect_filled(r, 2., p.outline_variant);
    let mut fill = r;
    fill.set_width((r.width() * fraction.min(1.)).max(2.));
    ui.painter().rect_filled(fill, 2., p.primary);
}

impl ReaderApp {
    pub(in crate::gui) fn desktop_history(&mut self, ui: &mut Ui, ctx: &Context, p: &Palette) {
        let old = self.desktop.history_view;
        let previous = self.settings.history_grouping;
        let changed = catalog::heading(
            ui,
            p,
            crate::i18n::t("Geçmiş"),
            &mut self.desktop.history_query,
            tr("Geçmişte ara", "Search history  ·  Ctrl+F"),
        )
        .0
        .changed();
        ui.horizontal(|ui| {
            for (view, label) in [
                (HistoryView::All, tr("Tümü", "All")),
                (HistoryView::Reading, tr("Okunuyor", "In progress")),
                (HistoryView::Finished, tr("Tamamlandı", "Finished")),
            ] {
                if tab(
                    ui,
                    p,
                    label,
                    self.desktop.history_view == view,
                    self.settings.reduce_motion,
                ) {
                    self.desktop.history_view = view;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if (!self.progress.entries.is_empty() || !self.history_meta.is_empty())
                    && icon_button(ui, p, Icon::Trash, crate::i18n::t("Tüm geçmişi sil")).clicked()
                {
                    self.history_confirm = Some(HistoryDelete::All);
                }
                preferences::choices(
                    ui,
                    p,
                    &mut self.settings.history_grouping,
                    &[
                        (HistoryGrouping::Title, tr("Başlık", "Title")),
                        (HistoryGrouping::Date, tr("Tarih", "Date")),
                        (HistoryGrouping::None, tr("Yok", "None")),
                    ],
                );
                text(ui, tr("Grupla", "Group by"), 13., p.on_surface_variant);
            });
        });
        let grouping = self.settings.history_grouping;
        if grouping != previous {
            self.settings.save();
        }
        let reset = changed || old != self.desktop.history_view || grouping != previous;
        if reset {
            self.desktop.history_sections.clear();
        }
        divider(ui, p);
        if let Some(error) = &self.history_error {
            text(ui, error, 14., p.error);
        }
        let rows = recent_chapters(
            &self.progress,
            &self.desktop.history_query,
            self.desktop.history_view,
        );
        let mut open = None;
        if rows.is_empty() {
            let (title, hint) = if self.progress.entries.is_empty() {
                (
                    crate::i18n::t("Geçmiş boş"),
                    crate::i18n::t("Okuduğunuz bölümler burada listelenir."),
                )
            } else {
                (
                    crate::i18n::t("Sonuç bulunamadı"),
                    tr(
                        "Aramayı veya filtreleri değiştirin.",
                        "Try a different search or filter.",
                    ),
                )
            };
            self.empty_state(ui, p, Icon::History, title, hint);
        } else {
            let now = now_ms();
            let today = Local::now().date_naive();
            let view = self.desktop.history_view;
            let mut scroll = ScrollArea::vertical()
                .id_salt("desktop_history")
                .auto_shrink([false, false]);
            if reset {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            // Painting covers needs mutable cache access. Defer only visible covers until the
            // chapter references into self.progress have been released.
            let (clip, covers) = scroll
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    let width = ui.available_width() - 10.;
                    let mut covers = Vec::new();
                    for section in groups(rows, grouping) {
                        let first = &section[0];
                        let mut limit = section.len();
                        match grouping {
                            HistoryGrouping::Title => {
                                ui.add_space(14.);
                                let (_, r) = ui.allocate_space(vec2(width, 84.));
                                let mut state = self
                                    .desktop
                                    .history_sections
                                    .get(first.title)
                                    .copied()
                                    .unwrap_or_default();
                                if ui.is_rect_visible(r) {
                                    let index =
                                        self.mangas.iter().position(|m| m.name == first.title);
                                    let source = index
                                        .map(|i| self.mangas[i].source_label.as_str())
                                        .or_else(|| {
                                            self.history_meta
                                                .get(first.title)
                                                .map(|m| m.source_label.as_str())
                                        })
                                        .unwrap_or_default();
                                    let source = display_source_label(source);
                                    covers.push((
                                        Rect::from_min_size(r.min + vec2(13., 9.), vec2(47., 66.)),
                                        first.title.to_owned(),
                                        index,
                                    ));
                                    if title_heading(
                                        ui,
                                        p,
                                        r,
                                        &section,
                                        &source,
                                        now,
                                        state != Expansion::Closed,
                                    ) {
                                        state = if state == Expansion::Closed {
                                            Expansion::Recent
                                        } else {
                                            Expansion::Closed
                                        };
                                        self.desktop
                                            .history_sections
                                            .insert(first.title.to_owned(), state);
                                    }
                                }
                                limit = state.visible(section.len());
                            }
                            HistoryGrouping::Date => {
                                ui.add_space(17.);
                                ui.label(
                                    RichText::new(day_name(first.entry.at, today))
                                        .font(font_medium(15.))
                                        .color(p.on_surface),
                                );
                                ui.add_space(6.);
                            }
                            HistoryGrouping::None => ui.add_space(6.),
                        }
                        if limit == 0 {
                            continue;
                        }
                        // Reserve the section as one block so a long series only lays out
                        // chapter controls for the rows in the viewport.
                        const ROW_H: f32 = 42.;
                        let (_, block) = ui.allocate_space(vec2(width, ROW_H * limit as f32));
                        let start = ((ui.clip_rect().top() - block.top()) / ROW_H).floor() as usize;
                        let end = ((ui.clip_rect().bottom() - block.top()) / ROW_H).ceil() as usize;
                        for i in start..end.min(limit) {
                            let row = &section[i];
                            let r = Rect::from_min_size(
                                block.min + vec2(0., ROW_H * i as f32),
                                vec2(width, ROW_H),
                            );
                            match chapter_row(ui, p, r, row, grouping, view, now) {
                                Some(Action::Remove) => {
                                    self.history_confirm = Some(HistoryDelete::One(
                                        row.title.into(),
                                        row.chapter.into(),
                                    ))
                                }
                                Some(Action::Open) => {
                                    open = Some((
                                        row.title.to_owned(),
                                        row.chapter.to_owned(),
                                        if progress_is_completed(row.entry) {
                                            0
                                        } else {
                                            row.entry.page
                                        },
                                    ))
                                }
                                None => (),
                            }
                        }
                        if grouping == HistoryGrouping::Title && section.len() > PREVIEW {
                            let more = section.len() - PREVIEW;
                            let (_, r) = ui.allocate_space(vec2(width, 36.));
                            if !ui.is_rect_visible(r) {
                                continue;
                            }
                            let label = if limit == PREVIEW {
                                crate::trf!("{more} bölüm daha göster", "Show {more} more")
                            } else {
                                tr("Daha az göster", "Show less").into()
                            };
                            let bounds = ui.painter().text(
                                r.left_center() + vec2(79., 0.),
                                Align2::LEFT_CENTER,
                                label,
                                font_medium(13.),
                                p.primary,
                            );
                            if ui
                                .interact(
                                    bounds.expand(6.),
                                    ui.id().with(("older", first.title)),
                                    Sense::click(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                let next = if limit == PREVIEW {
                                    Expansion::Full
                                } else {
                                    Expansion::Recent
                                };
                                self.desktop
                                    .history_sections
                                    .insert(first.title.to_owned(), next);
                            }
                        }
                    }
                    ui.add_space(14.);
                    (ui.clip_rect(), covers)
                })
                .inner;
            if !covers.is_empty() {
                let mut artwork =
                    ui.new_child(UiBuilder::new().id_salt("history_covers").max_rect(clip));
                artwork.set_clip_rect(clip);
                for (rect, title, index) in covers {
                    let texture = if let Some(i) = index {
                        self.cover_texture(ctx, i)
                    } else {
                        self.history_meta
                            .get(&title)
                            .map(|m| m.thumbnail.clone())
                            .and_then(|url| self.url_cover(ctx, &url))
                    };
                    ui_theme::paint_cover(&artwork, p, rect, texture.as_ref(), &title, 6.);
                }
            }
        }
        if let Some((title, chapter, page)) = open {
            self.resume_history_entry(ctx, &title, &chapter, page);
        }
        if self.history_confirm.is_some() {
            self.history_confirm_dialog(ctx, p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chapter_search_and_read_state_preserve_latest_first_and_saved_page() {
        let mut log = Progress::default();
        for (title, chapter, page, at) in [
            ("One", "Ch. 2", 3, 4),
            ("Two", "Ch. 29", 4, 8),
            ("One", "Extra", 1, 6),
        ] {
            log.entries.insert(
                (title.into(), chapter.into()),
                ProgressEntry { page, total: 5, at },
            );
        }
        let rows = recent_chapters(&log, " CH. 2 ", HistoryView::All);
        assert_eq!(
            rows.iter().map(|r| r.title).collect::<Vec<_>>(),
            ["Two", "One"]
        );
        let unfinished = recent_chapters(&log, "one", HistoryView::Reading);
        assert_eq!(
            unfinished.iter().map(|r| r.entry.page).collect::<Vec<_>>(),
            [1, 3]
        );
        let finished = recent_chapters(&log, "", HistoryView::Finished);
        assert_eq!(finished.len(), 1);
        assert_eq!(finished[0].chapter, "Ch. 29");
    }
    #[test]
    fn long_series_can_reveal_every_match_and_collapse_without_losing_history() {
        assert_eq!(Expansion::Recent.visible(2), 2);
        assert_eq!(Expansion::Recent.visible(57), 4);
        assert_eq!(Expansion::Full.visible(57), 57);
        assert_eq!(Expansion::Closed.visible(57), 0);
    }

    #[test]
    fn interleaved_titles_keep_latest_first_and_filter_before_grouping() {
        let mut log = Progress::default();
        for (title, chapter, at, page) in [
            ("A", "1", 1, 4),
            ("B", "7", 2, 2),
            ("A", "2", 3, 4),
            ("B", "8", 4, 4),
            ("A", "3", 5, 1),
        ] {
            log.entries.insert(
                (title.into(), chapter.into()),
                ProgressEntry { page, total: 5, at },
            );
        }
        let sections = |view| groups(recent_chapters(&log, "", view), HistoryGrouping::Title);
        let all = sections(HistoryView::All);
        assert_eq!(all.len(), 2);
        assert_eq!(
            all[0].iter().map(|r| r.chapter).collect::<Vec<_>>(),
            ["3", "2", "1"]
        );
        let finished = sections(HistoryView::Finished);
        assert_eq!(finished[0][0].title, "B");
        assert_eq!(
            finished[1].iter().map(|r| r.chapter).collect::<Vec<_>>(),
            ["2", "1"]
        );
        let flat = groups(
            recent_chapters(&log, "", HistoryView::All),
            HistoryGrouping::None,
        );
        assert_eq!(flat.len(), 1);
        assert_eq!(
            flat[0].iter().map(|r| r.chapter).collect::<Vec<_>>(),
            ["3", "8", "2", "7", "1"]
        );
    }

    #[test]
    fn date_sections_split_at_local_midnight_not_elapsed_days() {
        use chrono::TimeZone;
        let mut log = Progress::default();
        for (day, hour, minute) in [(10, 23, 59), (11, 0, 1), (11, 18, 0)] {
            let at = Local
                .with_ymd_and_hms(2026, 2, day, hour, minute, 0)
                .unwrap()
                .timestamp_millis() as u64;
            log.entries.insert(
                ("A".into(), hour.to_string()),
                ProgressEntry {
                    page: 1,
                    total: 4,
                    at,
                },
            );
        }
        let dates = groups(
            recent_chapters(&log, "", HistoryView::All),
            HistoryGrouping::Date,
        );
        assert_eq!(dates.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(dates[0][0].chapter, "18");
        assert_eq!(dates[1][0].chapter, "23");
    }
}
