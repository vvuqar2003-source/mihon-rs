use super::*;
use egui::{pos2, TextureHandle};
use std::time::Duration;

type Latest = HashMap<usize, (String, ProgressEntry)>;

fn unfinished(latest: &Latest) -> Vec<usize> {
    latest
        .iter()
        .filter(|(_, (_, e))| !progress_is_completed(e))
        .map(|(&index, _)| index)
        .collect()
}

#[derive(Default)]
pub(super) struct Carousel {
    newest: Option<(usize, u64)>,
    current: usize,
    slide: Option<(usize, f32, f64)>,
    drag: egui::Vec2,
    wheel: f32,
    last_wheel: f64,
    rotate_at: Option<f64>,
    last_pass: u64,
}

impl Carousel {
    fn select(&mut self, ids: &mut [usize], latest: &Latest) -> usize {
        ids.sort_unstable_by_key(|index| std::cmp::Reverse((latest[index].1.at, *index)));
        let at = latest[&ids[0]].1.at;
        if self.newest != Some((ids[0], at)) {
            *self = Self {
                newest: Some((ids[0], at)),
                current: ids[0],
                ..Self::default()
            };
        }
        ids.iter().position(|&id| id == self.current).unwrap_or(0)
    }

    fn gesture(&mut self, response: &egui::Response, now: f64) -> i32 {
        if response.drag_started() {
            self.drag = egui::Vec2::ZERO;
        }
        self.drag += response.drag_delta();
        if response.drag_stopped() && self.drag.x.abs() > self.drag.y.abs().max(36.) {
            return -self.drag.x.signum() as i32;
        }
        let (dx, discrete) = response.ctx.input(|i| {
            let discrete = i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Line,
                        ..
                    }
                )
            });
            (i.raw_scroll_delta.x, discrete)
        });
        if response.contains_pointer() && dx != 0. {
            if discrete {
                return -dx.signum() as i32;
            }
            // A trackpad flick can emit dozens of momentum events. Turn once per gesture.
            if now - self.last_wheel > 0.18 {
                self.wheel = 0.;
            }
            self.last_wheel = now;
            if self.wheel.abs() < 12. {
                self.wheel += dx;
                if self.wheel.abs() >= 12. {
                    return -self.wheel.signum() as i32;
                }
            }
        }
        0
    }

    fn advance(
        &mut self,
        ids: &[usize],
        pos: usize,
        mut step: i32,
        now: f64,
        rotate: bool,
        reduce: bool,
    ) -> usize {
        if !rotate || reduce || step != 0 {
            self.rotate_at = None;
        } else if now >= *self.rotate_at.get_or_insert(now + 8.) {
            step = 1;
            self.rotate_at = Some(now + 8.);
        }
        let next = (pos as i32 + step).rem_euclid(ids.len() as i32) as usize;
        if step != 0 && !reduce {
            self.slide = Some((ids[pos], step as f32, now));
        }
        self.current = ids[next];
        next
    }
}

impl ReaderApp {
    fn library_updates(&mut self, ui: &mut Ui, ctx: &Context, p: &Palette) {
        let count = self.pending_update_count();
        if count == 0 {
            return;
        }
        let mut changed = self
            .online_library
            .iter()
            .filter(|(_, e)| !e.new_chapters.is_empty());
        let mut label = new_chapters_label(count);
        if let Some((title, _)) = changed.next() {
            if changed.next().is_none() {
                label.push_str(&format!("   ·   {title}"));
            }
        }
        let (r, response) =
            ui.allocate_exact_size(vec2(ui.available_width() - 8., 40.), Sense::click());
        let pen = ui.painter();
        pen.rect_filled(
            r,
            7.,
            if response.hovered() {
                p.primary_container
            } else {
                p.surface_container
            },
        );
        let icon = |x, kind| {
            paint_icon(
                pen,
                Rect::from_center_size(pos2(x, r.center().y), vec2(19., 19.)),
                kind,
                p.primary,
                1.8,
            )
        };
        icon(r.left() + 21., Icon::Updates);
        icon(r.right() - 21., Icon::ArrowRight);
        let link = pen.text(
            r.right_center() - vec2(39., 0.),
            Align2::RIGHT_CENTER,
            tr("Güncellemeleri gör", "View updates"),
            font_medium(13.),
            p.primary,
        );
        let font = font_medium(14.);
        pen.text(
            r.left_center() + vec2(41., 0.),
            Align2::LEFT_CENTER,
            ui_theme::ellipsize(ctx, &label, &font, (link.left() - r.left() - 55.).max(0.)),
            font,
            p.on_surface,
        );
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            self.navigate(ctx, Tab::Updates, MorePage::Root, None);
        }
        ui.add_space(10.);
    }

    pub(super) fn continue_reading(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        p: &Palette,
        latest: &Latest,
    ) {
        if !self.desktop.library.filtered() {
            self.library_updates(ui, ctx, p);
        }
        let mut ids = unfinished(latest);
        if ids.is_empty() {
            self.desktop.carousel = Carousel::default();
            return;
        }
        let multi = ids.len() > 1;
        let (r, response) = ui.allocate_exact_size(
            vec2(ui.available_width() - 8., 204.),
            if multi {
                Sense::click_and_drag()
            } else {
                Sense::click()
            },
        );
        ui.add_space(20.);
        let state = &mut self.desktop.carousel;
        if !ui.is_rect_visible(r) {
            state.rotate_at = None;
            return;
        }
        let (now, focused) = ctx.input(|i| (i.time, i.focused));
        let pos = state.select(&mut ids, latest);
        let pass = ctx.cumulative_pass_nr();
        if pass > state.last_pass + 1 {
            state.rotate_at = None;
        }
        state.last_pass = pass;
        let mut step = 0;
        let controls = r.right_top() + vec2(-34., 32.);
        let mut buttons = Vec::new();
        if multi {
            step = state.gesture(&response, now);
            for (dir, x, icon, tip) in [
                (-1, -40., Icon::Back, tr("Önceki seri", "Previous series")),
                (1, 0., Icon::ArrowRight, tr("Sonraki seri", "Next series")),
            ] {
                let area = Rect::from_center_size(controls + vec2(x, 0.), vec2(34., 34.));
                let button = ui
                    .interact(area, response.id.with(dir), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(tip);
                if button.clicked() {
                    step = dir;
                }
                buttons.push((area, icon, button.hovered()));
            }
        }
        let reduce = self.settings.reduce_motion;
        let rotate = multi
            && self.settings.auto_rotate_continue
            && focused
            && !response.contains_pointer()
            && !response.dragged();
        let pos = state.advance(&ids, pos, step, now, rotate, reduce);
        if let Some(at) = state.rotate_at {
            ctx.request_repaint_after(Duration::from_secs_f64(at - now));
        }
        let index = ids[pos];
        let mut offset = 0.;
        let mut canvas = ui.new_child(egui::UiBuilder::new().max_rect(r));
        canvas.set_clip_rect(ui.clip_rect().intersect(r));
        if let Some((old, dir, start)) = state.slide {
            let t = ((now - start) / 0.23).clamp(0., 1.) as f32;
            if t < 1. && !reduce && latest.contains_key(&old) && multi {
                offset = dir * (r.width() + 8.) * (1. - t).powi(3);
                self.paint_continue(
                    &canvas,
                    p,
                    r.translate(vec2(offset - dir * (r.width() + 8.), 0.)),
                    old,
                    latest,
                    multi,
                    false,
                );
                ctx.request_repaint();
            } else {
                state.slide = None;
            }
        }
        self.paint_continue(
            &canvas,
            p,
            r.translate(vec2(offset, 0.)),
            index,
            latest,
            multi,
            response.hovered(),
        );
        if multi {
            let pen = ui.painter();
            pen.text(
                controls - vec2(69., 0.),
                Align2::RIGHT_CENTER,
                format!("{} / {}", pos + 1, ids.len()),
                font_medium(13.),
                p.on_surface,
            );
            for (area, icon, hovered) in buttons {
                pen.rect_filled(
                    area,
                    17.,
                    Palette::mix(
                        p.surface_container,
                        p.primary,
                        if hovered { 0.42 } else { 0.23 },
                    ),
                );
                paint_icon(pen, area.shrink(7.), icon, p.on_surface, 1.9);
            }
        }
        let (chapter, entry) = &latest[&index];
        let title = &self.mangas[index].name;
        if response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("{title}\n{chapter}"))
            .clicked()
        {
            self.resume_history_entry(ctx, &title.clone(), chapter, entry.page);
        }
    }

    fn paint_continue(
        &mut self,
        ui: &Ui,
        p: &Palette,
        r: Rect,
        index: usize,
        latest: &Latest,
        multi: bool,
        hover: bool,
    ) {
        let cover = self.cover_texture(ui.ctx(), index);
        let manga = &self.mangas[index];
        let (chapter, entry) = &latest[&index];
        let width = (r.width() * 0.37).min(385.);
        let left = r.left() + width * 0.94;
        backdrop(
            ui,
            p,
            r,
            width,
            cover.as_ref(),
            &manga.name,
            self.manga_cover_tint(index),
        );
        let pen = ui.painter();
        let at = |y| pos2(left, r.top() + y);
        let room = r.right() - left - 20.;
        let age = format_ago(now_ms(), entry.at);
        let source = display_source_label(manga.source_label.split(" [").next().unwrap_or_default());
        let meta = if source.is_empty() || (multi && room < 420.) {
            age
        } else {
            format!("{source}   ·   {age}")
        };
        let ink = Palette::mix(p.on_surface_variant, p.on_surface, 0.36);
        for (text, y, font, color, w) in [
            (
                meta.as_str(),
                32.,
                font_regular(13.),
                ink,
                room - if multi { 145. } else { 0. },
            ),
            (
                manga.name.as_str(),
                69.,
                font_bold(if room > 435. { 28. } else { 22. }),
                p.on_surface,
                room,
            ),
            (chapter.as_str(), 103., font_regular(16.), ink, room),
        ] {
            if w > 32. {
                pen.text(
                    at(y),
                    Align2::LEFT_CENTER,
                    ui_theme::ellipsize(ui.ctx(), text, &font, w),
                    font,
                    color,
                );
            }
        }
        let action = Rect::from_min_size(at(137.), vec2(140., 42.));
        pen.rect_filled(
            action,
            8.,
            if hover {
                Palette::mix(p.primary, p.on_primary, 0.09)
            } else {
                p.primary
            },
        );
        paint_icon(
            pen,
            Rect::from_center_size(action.left_center() + vec2(25., 0.), vec2(20., 20.)),
            Icon::Play,
            p.on_primary,
            2.,
        );
        pen.text(
            action.left_center() + vec2(44., 0.),
            Align2::LEFT_CENTER,
            tr("Devam et", "Continue"),
            font_medium(14.),
            p.on_primary,
        );
        let shown = entry.page.saturating_add(1).min(entry.total);
        let track_w = (room - 164.).min(280.);
        if track_w > 0. {
            let page = crate::trf!("Sayfa {shown} / {}", "Page {shown} / {}", entry.total);
            if track_w >= 112. {
                pen.text(
                    at(148.) + vec2(164., 0.),
                    Align2::LEFT_CENTER,
                    page,
                    font_medium(13.),
                    ink,
                );
            }
            let track = Rect::from_min_size(
                at(if track_w >= 112. { 167. } else { 156. }) + vec2(164., 0.),
                vec2(track_w, 4.),
            );
            let track_palette = Palette {
                outline_variant: Palette::mix(p.surface_container, p.on_surface, 0.28),
                ..*p
            };
            history::progress_line(ui, &track_palette, track, shown, entry.total);
        }
    }
}

fn cover_crop(image: egui::Vec2, area: egui::Vec2) -> Rect {
    let scale = (area.x / image.x).max(area.y / image.y);
    let visible = area / (image * scale);
    // Portrait covers usually put the face above the midpoint and lettering at the foot.
    Rect::from_min_size(
        pos2((1. - visible.x) * 0.5, (1. - visible.y) * 0.38),
        visible,
    )
}

fn backdrop(
    ui: &Ui,
    p: &Palette,
    r: Rect,
    width: f32,
    cover: Option<&TextureHandle>,
    title: &str,
    tint: Option<Color32>,
) {
    let end = Palette::mix(p.surface_container, p.primary, 0.14);
    let start = Palette::mix(p.surface_container, tint.unwrap_or(p.primary), 0.16);
    ui.painter().rect_filled(r, 12., end);
    let art = Rect::from_min_size(r.min, vec2(width, r.height()));
    if let Some(tex) = cover {
        egui::Image::new(tex)
            .uv(cover_crop(tex.size_vec2(), art.size()))
            .rounding(egui::Rounding {
                nw: 12.,
                sw: 12.,
                ne: 0.,
                se: 0.,
            })
            .paint_at(ui, art);
    } else {
        ui_theme::paint_placeholder_cover(ui, art, title, 12.);
    }
    let mut mesh = egui::Mesh::default();
    for (x, color) in [
        (width * 0.41, Color32::TRANSPARENT),
        (width * 0.57, Palette::alpha(start, 38)),
        (width * 0.78, Palette::alpha(start, 191)),
        (width * 0.93, start),
        (r.width() - 12., end),
    ] {
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(r.left_top() + vec2(x, 0.), color);
        mesh.colored_vertex(r.left_bottom() + vec2(x, 0.), color);
        if i > 0 {
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i, i + 1);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_all_in_progress_series_and_returns_to_newest_after_reading() {
        let mut latest: Latest = (0..16)
            .map(|i| {
                (
                    i,
                    (
                        format!("Chapter {i}"),
                        ProgressEntry {
                            page: i + 1,
                            total: 17,
                            at: i as u64,
                        },
                    ),
                )
            })
            .collect();
        let mut state = Carousel::default();
        let mut ids = unfinished(&latest);
        let first = state.select(&mut ids, &latest);
        assert_eq!(ids, (0..15).rev().collect::<Vec<_>>());
        let last = state.advance(&ids, first, -1, 1., false, false);
        assert_eq!(latest[&ids[last]].0, "Chapter 0");
        assert_eq!(latest[&ids[last]].1.page, 1);
        assert_eq!(state.select(&mut ids, &latest), last);
        assert_eq!(state.advance(&ids, last, 1, 2., false, false), first);
        latest.get_mut(&5).unwrap().1.at = 100;
        let picked = state.select(&mut ids, &latest);
        assert_eq!(ids[picked], 5);
    }

    #[test]
    fn rotation_waits_a_full_interval_after_pause_and_respects_reduce_motion() {
        let mut state = Carousel::default();
        let ids = [1, 2];
        assert_eq!(state.advance(&ids, 0, 0, 0., true, false), 0);
        assert_eq!(state.advance(&ids, 0, 0, 8., false, false), 0);
        assert_eq!(state.advance(&ids, 0, 0, 20., true, false), 0);
        assert_eq!(state.advance(&ids, 0, 0, 27.9, true, false), 0);
        assert_eq!(state.advance(&ids, 0, 0, 28., true, false), 1);
        assert_eq!(state.advance(&ids, 1, 0, 40., true, true), 1);
        assert_eq!(state.advance(&ids, 1, 0, 50., true, true), 1);
        assert_eq!(state.advance(&ids, 1, 1, 51., false, true), 0);
    }

    #[test]
    fn wheel_turns_only_on_horizontal_intent_and_once_per_flick() {
        use egui::{Event, Modifiers, MouseWheelUnit};
        let ctx = Context::default();
        let mut state = Carousel::default();
        let mut frame = |now, delta, modifiers| {
            let mut step = 0;
            let events = vec![
                Event::PointerMoved(pos2(60., 50.)),
                Event::MouseWheel {
                    unit: MouseWheelUnit::Point,
                    delta,
                    modifiers,
                },
            ];
            let _ = ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let (_, response) =
                            ui.allocate_exact_size(vec2(480., 204.), Sense::click_and_drag());
                        step = state.gesture(&response, now);
                    });
                },
            );
            step
        };
        frame(0., vec2(0., 0.), Modifiers::NONE);
        assert_eq!(frame(1., vec2(0., -60.), Modifiers::NONE), 0);
        assert_eq!(frame(2., vec2(0., -60.), Modifiers::SHIFT), 1);
        assert_eq!(frame(2.05, vec2(-20., 0.), Modifiers::NONE), 0);
        assert_eq!(frame(3., vec2(20., 0.), Modifiers::NONE), -1);
    }

    #[test]
    fn portrait_and_landscape_fill_without_stretching_or_sampling_outside_the_cover() {
        for image in [vec2(140., 200.), vec2(750., 190.)] {
            let area = vec2(320., 204.);
            let uv = cover_crop(image, area);
            let cropped = uv.size() * image;
            assert!(Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)).contains_rect(uv));
            assert!((cropped.x / cropped.y - area.x / area.y).abs() < 0.001);
            assert!(uv.width() == 1. || uv.height() == 1.);
        }
    }
}
