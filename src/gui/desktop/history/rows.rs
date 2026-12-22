use super::*;
use egui::{pos2, Stroke};

pub(super) fn title_heading(
    ui: &mut Ui,
    p: &Palette,
    r: Rect,
    rows: &[Reading<'_>],
    source: &str,
    now: u64,
    expanded: bool,
) -> bool {
    let row = &rows[0];
    let resp = ui
        .interact(r, ui.id().with(("series", row.title)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let pen = ui.painter();
    pen.rect_filled(
        r,
        9.,
        if resp.hovered() {
            p.surface_high
        } else {
            p.surface_container
        },
    );
    let count = match rows.len() {
        1 => tr("1 bölüm", "1 chapter").to_owned(),
        n => crate::trf!("{n} bölüm", "{n} chapters"),
    };
    let source = source.split(" [").next().unwrap_or(source);
    let subtitle = if source.is_empty() {
        count
    } else {
        format!("{source}   ·   {count}")
    };
    let end = r.right_center() - vec2(53., 0.);
    let read = age(now, row.entry.at);
    let last = pen.text(
        end,
        Align2::RIGHT_CENTER,
        crate::trf!("Son okuma {read}", "Last read {read}"),
        font_regular(13.),
        p.on_surface_variant,
    );
    let start = r.left_center() + vec2(79., 0.);
    for (label, y, font, color) in [
        (row.title, -12., font_bold(17.), p.on_surface),
        (&subtitle, 13., font_regular(13.), p.on_surface_variant),
    ] {
        pen.text(
            start + vec2(0., y),
            Align2::LEFT_CENTER,
            ui_theme::ellipsize(ui.ctx(), label, &font, last.left() - start.x - 16.),
            font,
            color,
        );
    }
    let c = r.right_center() - vec2(25., 0.);
    let d = if expanded { 1. } else { -1. };
    pen.add(egui::Shape::line(
        vec![
            c + vec2(-5., -2.5 * d),
            c + vec2(0., 2.5 * d),
            c + vec2(5., -2.5 * d),
        ],
        Stroke::new(1.8, p.on_surface_variant),
    ));
    resp.on_hover_ui(|ui| {
        ui.label(row.title);
        if let Some(time) = local_time(row.entry.at) {
            ui.label(time.format("%Y-%m-%d  %H:%M").to_string());
        }
    })
    .clicked()
}

pub(super) enum Action {
    Open,
    Remove,
}

pub(super) fn chapter_row(
    ui: &mut Ui,
    p: &Palette,
    r: Rect,
    row: &Reading<'_>,
    grouping: HistoryGrouping,
    view: HistoryView,
    now: u64,
) -> Option<Action> {
    let id = ui.id().with((row.title, row.chapter));
    let remove = Rect::from_center_size(r.right_center() - vec2(22., 0.), vec2(40., 40.));
    let read = Rect::from_min_max(r.min, pos2(remove.left() - 2., r.bottom()));
    let open = ui
        .interact(read, id.with("read"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let delete = ui
        .interact(remove, id.with("remove"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let pen = ui.painter();
    let finished = progress_is_completed(row.entry);
    let grouped = grouping == HistoryGrouping::Title;
    let first = r.left() + if grouped { 79. } else { 13. };
    let y = r.center().y;
    if open.hovered() || delete.hovered() {
        pen.rect_filled(r.shrink2(vec2(0., 1.)), 6., p.surface_high);
    }
    pen.line_segment(
        [pos2(first, r.bottom()), r.right_bottom()],
        Stroke::new(1., Palette::alpha(p.outline_variant, 150)),
    );
    let when = r.right() - 111.;
    let progress = when
        - if grouping == HistoryGrouping::Date {
            85.
        } else {
            153.
        };
    let end = progress
        - if view != HistoryView::Finished && (grouped || r.width() > 780.) {
            161.
        } else {
            102.
        };
    let room = end - first;
    let chapter_x = if grouped { first } else { first + room * 0.46 };
    if !grouped {
        let font = font_medium(14.);
        pen.text(
            pos2(first, y),
            Align2::LEFT_CENTER,
            ui_theme::ellipsize(ui.ctx(), row.title, &font, chapter_x - first - 16.),
            font,
            p.on_surface,
        );
    }
    let font = font_regular(14.);
    pen.text(
        pos2(chapter_x, y),
        Align2::LEFT_CENTER,
        ui_theme::ellipsize(ui.ctx(), row.chapter, &font, end - chapter_x),
        font,
        if open.hovered() {
            p.primary
        } else {
            p.on_surface
        },
    );
    let shown = row.entry.page.saturating_add(1).min(row.entry.total);
    let label = if finished && row.entry.total > 1 && view == HistoryView::Finished {
        crate::trf!("{} sayfa", "{} pages", row.entry.total)
    } else if finished {
        tr("Tamamlandı", "Finished").to_owned()
    } else {
        format!("{shown} / {}", row.entry.total)
    };
    let status = pen.text(
        pos2(progress, y),
        Align2::RIGHT_CENTER,
        label,
        font_regular(13.),
        if finished {
            p.on_surface_variant
        } else {
            p.primary
        },
    );
    if !finished && (grouped || r.width() > 780.) {
        progress_line(
            ui,
            p,
            Rect::from_center_size(pos2(status.left() - 41., y), vec2(58., 3.)),
            shown,
            row.entry.total,
        );
    }

    let date = if grouping == HistoryGrouping::Date {
        local_time(row.entry.at)
            .map(|dt| dt.format("%H:%M").to_string())
            .unwrap_or_else(|| "—".into())
    } else {
        age(now, row.entry.at)
    };
    pen.text(
        pos2(when, y),
        Align2::RIGHT_CENTER,
        date,
        font_regular(13.),
        p.on_surface_variant,
    );
    paint_icon(
        pen,
        Rect::from_center_size(read.right_center() - vec2(21., 0.), vec2(19., 19.)),
        if finished { Icon::Refresh } else { Icon::Play },
        p.primary,
        1.9,
    );
    paint_icon(
        pen,
        Rect::from_center_size(remove.center(), vec2(17., 17.)),
        Icon::Trash,
        if delete.hovered() {
            p.error
        } else {
            p.on_surface_variant
        },
        1.7,
    );
    let verb = if finished {
        tr("Tekrar oku", "Read again")
    } else {
        tr("Devam et", "Continue")
    };
    if delete
        .on_hover_text(tr("Geçmişten kaldır", "Remove from history"))
        .clicked()
    {
        Some(Action::Remove)
    } else if open
        .on_hover_ui(|ui| {
            let timestamp = local_time(row.entry.at)
                .map(|dt| dt.format("%Y-%m-%d  %H:%M").to_string())
                .unwrap_or_else(|| "—".into());
            ui.label(format!(
                "{}\n{}\n{timestamp}   ·   {verb}",
                row.title, row.chapter
            ));
        })
        .clicked()
    {
        Some(Action::Open)
    } else {
        None
    }
}
