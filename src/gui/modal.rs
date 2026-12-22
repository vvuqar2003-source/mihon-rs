//! Shared presentation for blocking dialogs. The caller owns the decision, including
//! whether an operation failed and the dialog should remain open.
use super::*;
use desktop::tr;
use egui::{vec2, Align, Align2, Color32, Context, Id, LayerId, Order, Ui};

const ENTER: f64 = 0.17;
const EXIT: f64 = 0.115;

#[derive(Clone)]
struct Active {
    layer: LayerId,
    since: f64,
    previous_focus: Option<Id>,
    awaiting_layout: bool,
    pass: u64,
}

#[derive(Clone)]
struct Exit {
    since: f64,
    shapes: Arc<Vec<egui::epaint::ClippedShape>>,
    _texture: Option<egui::TextureHandle>,
}

fn key() -> Id {
    Id::new("mihon-dialog")
}

fn amount(elapsed: f64, duration: f64) -> f32 {
    let t = (elapsed / duration).clamp(0., 1.) as f32;
    1. - (1. - t).powi(3)
}

pub(super) fn begin(ctx: &Context, reduce: bool) -> bool {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        d.insert_temp(key(), reduce);
        if d.get_temp::<Active>(key())
            .is_some_and(|a| a.pass + 1 < pass)
        {
            d.remove::<Active>(key());
        }
        if reduce {
            d.remove::<Exit>(key());
        }
        d.get_temp::<Active>(key()).is_some() || d.get_temp::<Exit>(key()).is_some()
    })
}

fn backdrop(ctx: &Context, opacity: f32) -> bool {
    let screen = ctx.screen_rect();
    let area = egui::Area::new(key().with("shade"))
        .order(Order::Middle)
        .sense(egui::Sense::hover())
        .fixed_pos(screen.min)
        .fade_in(false)
        .default_size(screen.size());
    ctx.move_to_top(area.layer());
    area.show(ctx, |ui| {
        let (rect, hit) = ui.allocate_exact_size(
            screen.size(),
            egui::Sense {
                focusable: false,
                ..egui::Sense::click_and_drag()
            },
        );
        ui.painter()
            .rect_filled(rect, 0., Color32::from_black_alpha((145. * opacity) as u8));
        hit.clicked()
    })
    .inner
}

pub(crate) fn show(
    ctx: &Context,
    name: &'static str,
    p: &Palette,
    width: f32,
    title: &str,
    body: impl FnOnce(&mut Ui, bool),
) -> bool {
    let pass = ctx.cumulative_pass_nr();
    let layer = LayerId::new(Order::Foreground, key().with(name));
    let now = ctx.input(|i| i.time);
    let (old, reduced) = ctx.data(|d| {
        (
            d.get_temp::<Active>(key()),
            d.get_temp::<bool>(key()).unwrap_or(false),
        )
    });
    if old
        .as_ref()
        .is_some_and(|a| a.pass == pass && a.layer != layer)
    {
        return false;
    }
    let first = old.as_ref().is_none_or(|a| a.layer != layer);
    let initialize = first || old.as_ref().is_some_and(|a| a.awaiting_layout);
    let since = if first {
        now
    } else {
        old.as_ref().unwrap().since
    };
    let previous_focus = if first {
        ctx.memory_mut(|m| {
            let focused = m.focused();
            if let Some(id) = focused {
                m.surrender_focus(id);
            }
            focused
        })
    } else {
        old.and_then(|a| a.previous_focus)
    };
    ctx.data_mut(|d| {
        d.remove::<Exit>(key());
        d.insert_temp(
            key(),
            Active {
                layer,
                since,
                previous_focus,
                awaiting_layout: false,
                pass,
            },
        );
    });
    let progress = if reduced {
        1.
    } else {
        amount(now - since, ENTER)
    };
    if progress < 1. {
        ctx.request_repaint();
    }
    let mut cancelled =
        backdrop(ctx, progress) || ctx.input(|i| settings::pressed_once(i, egui::Key::Escape));
    let screen = ctx.screen_rect();
    let width = width.min(screen.width() - 32.).max(180.);
    let pad = if width < 400. { 16. } else { 24. };
    let inner = width - 2. * pad;
    let height = (screen.height() - 40.).max(150.);
    let end = layer.id.with("end");
    let keyboard = layer.id.with("keyboard");
    let (tab, reverse, pointer) = ctx.input(|i| {
        (
            i.key_pressed(egui::Key::Tab),
            i.modifiers.shift,
            i.pointer.any_pressed(),
        )
    });
    if first || tab || pointer {
        ctx.data_mut(|d| d.insert_temp(keyboard, tab));
    }
    ctx.move_to_top(layer);
    egui::Area::new(layer.id)
        .order(layer.order)
        .sense(egui::Sense {
            focusable: false,
            ..egui::Sense::click()
        })
        .movable(false)
        .fade_in(false)
        .default_size(vec2(width, height))
        .anchor(Align2::CENTER_CENTER, vec2(0., 12. * (1. - progress)))
        .show(ctx, |ui| {
            ui.multiply_opacity(progress);
            egui::Frame::none()
                .fill(if p.is_dark {
                    p.surface_container
                } else {
                    p.surface
                })
                .rounding(if p.desktop { 14. } else { 22. })
                .stroke(egui::Stroke::new(1., p.outline_variant))
                .shadow(egui::epaint::Shadow {
                    offset: vec2(0., 8.),
                    blur: 26.,
                    spread: 0.,
                    color: Color32::from_black_alpha(64),
                })
                .inner_margin(egui::Margin {
                    left: pad,
                    right: pad,
                    top: 14.,
                    bottom: 20.,
                })
                .show(ui, |ui| {
                    ui.set_width(inner);
                    ui.set_max_height(height - 36.);
                    ui.spacing_mut().item_spacing = vec2(8., 5.);
                    ui.style_mut()
                        .text_styles
                        .insert(egui::TextStyle::Body, ui_theme::font_regular(15.));
                    let close = ui
                        .horizontal(|ui| {
                            ui.allocate_ui_with_layout(
                                vec2(inner - 50., 42.),
                                egui::Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.set_width(inner - 50.);
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(title)
                                                .font(ui_theme::font_bold(20.))
                                                .color(p.on_surface),
                                        )
                                        .wrap(),
                                    )
                                },
                            );
                            // Shift+Tab from Close should go to the last dialog control.
                            // egui chooses the previous widget when the focused id registers.
                            if tab && reverse && ui.memory(|m| m.has_focus(ui.next_auto_id())) {
                                ui.memory_mut(|m| m.request_focus(end));
                            }
                            ui_theme::icon_button(ui, p, Icon::Close, tr("Kapat", "Close"))
                        })
                        .inner;
                    cancelled |= close.clicked();
                    if initialize && !ui.is_sizing_pass() {
                        close.request_focus();
                    }
                    ui.add_space(8.);
                    egui::ScrollArea::vertical()
                        .id_salt("dialog-body")
                        .max_height((height - 94.).max(64.))
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.set_width(inner);
                            // egui measures a new Area with invisible, disabled controls.
                            // Focus can only be assigned on its first interactive pass.
                            if ui.is_sizing_pass() {
                                ctx.data_mut(|d| {
                                    if let Some(mut a) = d.get_temp::<Active>(key()) {
                                        a.awaiting_layout = true;
                                        d.insert_temp(key(), a);
                                    }
                                });
                            }
                            body(ui, initialize && !ui.is_sizing_pass());
                        });
                    if !ui.is_sizing_pass() {
                        ui.memory_mut(|m| m.interested_in_focus(end));
                        let focused = ctx.memory(|m| m.focused());
                        let outside = focused
                            .and_then(|id| ctx.read_response(id))
                            .is_none_or(|r| r.layer_id != layer);
                        if outside {
                            close.request_focus();
                        }
                    }
                });
        });
    if let Some(response) = ctx
        .memory(|m| m.focused())
        .and_then(|id| ctx.read_response(id))
    {
        if response.layer_id != layer {
            response.surrender_focus();
        } else if response.has_focus()
            && ctx.data(|d| d.get_temp::<bool>(keyboard).unwrap_or(false))
        {
            ctx.layer_painter(layer)
                .rect_stroke(response.rect.expand(1.), 6., (1.5, p.primary));
        }
    }
    cancelled
}

/// Take a paint-only copy on dismissal. The old controls disappear immediately,
/// so a second click cannot repeat a delete or submit action during the fade.
pub(crate) fn dismiss(ctx: &Context) {
    dismiss_with_texture(ctx, None);
}

pub(crate) fn is_open(ctx: &Context, name: &'static str) -> bool {
    ctx.data(|d| {
        d.get_temp::<Active>(key())
            .is_some_and(|a| a.layer.id == key().with(name))
    })
}

pub(crate) fn dismiss_with_texture(ctx: &Context, texture: Option<egui::TextureHandle>) {
    let (active, reduce) = ctx.data_mut(|d| {
        (
            {
                let a = d.get_temp::<Active>(key());
                d.remove::<Active>(key());
                a
            },
            d.get_temp::<bool>(key()).unwrap_or(false),
        )
    });
    let Some(active) = active else { return };
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
        if let Some(id) = active.previous_focus {
            m.request_focus(id);
        }
    });
    if !reduce {
        let since = ctx.input(|i| i.time);
        let shapes = ctx.graphics(|g| {
            g.get(active.layer)
                .map(|list| list.all_entries().cloned().collect())
                .unwrap_or_default()
        });
        ctx.data_mut(|d| {
            d.insert_temp(
                key(),
                Exit {
                    since,
                    shapes: Arc::new(shapes),
                    _texture: texture,
                },
            )
        });
    }
    ctx.request_repaint();
}

pub(super) fn finish(ctx: &Context) {
    let Some(exit) = ctx.data(|d| d.get_temp::<Exit>(key())) else {
        return;
    };
    let t = ((ctx.input(|i| i.time) - exit.since) / EXIT).clamp(0., 1.) as f32;
    if t <= 0. {
        return;
    }
    if t >= 1. {
        ctx.data_mut(|d| d.remove::<Exit>(key()));
        ctx.request_repaint();
        return;
    }
    let opacity = 1. - t * t;
    backdrop(ctx, opacity);
    let mut painter = ctx.layer_painter(LayerId::new(Order::Foreground, key().with("exit")));
    painter.set_opacity(opacity);
    let offset = vec2(0., 8. * t * t);
    for item in exit.shapes.iter() {
        let mut shape = item.shape.clone();
        shape.translate(offset);
        painter
            .with_clip_rect(item.clip_rect.translate(offset))
            .add(shape);
    }
    ctx.request_repaint();
}

pub(crate) fn description(ui: &mut Ui, p: &Palette, text: &str) {
    paragraph(ui, p.on_surface_variant, text);
}

pub(super) fn paragraph(ui: &mut Ui, color: Color32, text: &str) {
    let mut job = egui::text::LayoutJob::simple(
        text.to_owned(),
        ui_theme::font_regular(15.),
        color,
        ui.available_width(),
    );
    job.sections[0].format.line_height = Some(22.);
    ui.label(job);
}

pub(super) fn choice(ui: &mut Ui, p: &Palette, label: &str, selected: bool) -> bool {
    let (rect, hit) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), egui::Sense::click());
    hit.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, label)
    });
    let painter = ui.painter();
    if selected || hit.hovered() {
        painter.rect_filled(
            rect,
            9.,
            Palette::mix(
                if p.is_dark {
                    p.surface_container
                } else {
                    p.surface
                },
                p.primary,
                if selected { 0.19 } else { 0.09 },
            ),
        );
    }
    let center = rect.left_center() + vec2(20., 0.);
    painter.circle_stroke(
        center,
        8.,
        (
            1.6,
            if selected {
                p.primary
            } else {
                p.on_surface_variant
            },
        ),
    );
    if selected {
        painter.circle_filled(center, 4.5, p.primary);
    }
    let font = ui_theme::font_regular(15.);
    let text = ui_theme::ellipsize(ui.ctx(), label, &font, rect.width() - 50.);
    painter.text(
        center + vec2(20., 0.),
        Align2::LEFT_CENTER,
        &text,
        font,
        p.on_surface,
    );
    if text != label {
        hit.clone().on_hover_text(label);
    }
    hit.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

pub(crate) fn footer<R>(ui: &mut Ui, buttons: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 40.),
        egui::Layout::right_to_left(Align::Center).with_main_wrap(true),
        buttons,
    )
    .inner
}

pub(crate) fn actions(
    ui: &mut Ui,
    p: &Palette,
    label: &str,
    kind: ButtonKind,
    enabled: bool,
) -> (bool, bool) {
    ui.add_space(16.);
    let cancel_label = tr("Vazgeç", "Cancel");
    let width = ui_theme::button_widths(ui, cancel_label, None).1
        + ui.spacing().item_spacing.x
        + ui_theme::button_widths(ui, label, None).1;
    // Keep visual order and keyboard order identical, even for destructive buttons.
    ui.horizontal_wrapped(|ui| {
        ui.add_space((ui.available_width() - width).max(0.));
        let cancel =
            ui_theme::m3_button(ui, p, ButtonKind::Text, cancel_label, None, true).clicked();
        let accept = ui_theme::m3_button(ui, p, kind, label, None, enabled).clicked();
        (accept, cancel)
    })
    .inner
}

pub(super) fn subject(ui: &mut Ui, p: &Palette, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .font(ui_theme::font_medium(16.))
            .color(p.on_surface),
    );
    ui.add_space(3.);
}

pub(super) fn confirm(
    ctx: &Context,
    p: &Palette,
    name: &'static str,
    title: &str,
    item: Option<&str>,
    message: &str,
    label: &str,
) -> (bool, bool) {
    let mut decision = (false, false);
    let cancel = show(ctx, name, p, 456., title, |ui, _| {
        if let Some(item) = item {
            subject(ui, p, item);
        }
        description(ui, p, message);
        decision = actions(ui, p, label, ButtonKind::Error, true);
    });
    let close = cancel || decision.1 || decision.0;
    if close {
        dismiss(ctx);
    }
    (decision.0 && !cancel, close)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(
        ctx: &Context,
        now: f64,
        events: Vec<egui::Event>,
        reduced: bool,
        open: bool,
    ) -> (bool, bool, bool) {
        let mut blocked = false;
        let mut decision = (false, false);
        let input = egui::RawInput {
            time: Some(now),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(800., 600.),
            )),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            blocked = begin(ctx, reduced);
            if open {
                decision = confirm(
                    ctx,
                    &Palette::mihon_dark(),
                    "test",
                    "Delete chapter",
                    Some("Volume 1"),
                    "This removes one download.",
                    "Delete",
                );
            }
            finish(ctx);
        });
        (blocked, decision.0, decision.1)
    }

    #[test]
    fn tab_wraps_both_ways_and_visits_cancel_before_delete() {
        let ctx = Context::default();
        ui_theme::install_fonts(&ctx);
        let draw = |shift: Option<bool>| {
            let mut input = egui::RawInput::default();
            if let Some(shift) = shift {
                input.modifiers.shift = shift;
                for pressed in [true, false] {
                    input.events.push(egui::Event::Key {
                        key: egui::Key::Tab,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: input.modifiers,
                    });
                }
            }
            let _ = ctx.run(input, |ctx| {
                begin(ctx, true);
                egui::CentralPanel::default().show(ctx, |ui| {
                    let _ = ui.button("Behind");
                });
                confirm(
                    ctx,
                    &Palette::mihon_dark(),
                    "test",
                    "Delete",
                    None,
                    "Delete this chapter?",
                    "Delete",
                );
                finish(ctx);
            });
            ctx.memory(|m| m.focused())
                .and_then(|id| ctx.read_response(id))
        };
        draw(None);
        let close = draw(None).unwrap();
        let cancel = draw(Some(false)).unwrap();
        let delete = draw(Some(false)).unwrap();
        assert_eq!(cancel.layer_id, close.layer_id);
        assert_eq!(delete.layer_id, close.layer_id);
        assert!(cancel.rect.center().x < delete.rect.center().x);
        assert_eq!(draw(Some(false)).unwrap().id, close.id);
        draw(Some(true));
        assert_eq!(draw(None).unwrap().id, delete.id);
    }

    #[test]
    fn short_picker_keeps_both_actions_visible_with_many_files() {
        let mut app = titles::tests::TestApp::new("picker-height");
        for n in 0..18 {
            fs::create_dir_all(app.library.join(n.to_string())).unwrap();
        }
        app.open_local_picker(LocalPickerMode::File);
        let ctx = Context::default();
        ui_theme::install_fonts(&ctx);
        for now in [0., 0.1, 0.2] {
            let input = egui::RawInput {
                time: Some(now),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(900., 620.),
                )),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                begin(ctx, true);
                app.local_picker_ui(ctx);
                finish(ctx);
            });
            if now == 0.2 {
                for label in [tr("Dosya ekle", "Add file"), tr("Vazgeç", "Cancel")] {
                    let (pos, clip) = output
                        .shapes
                        .iter()
                        .find_map(|item| match &item.shape {
                            egui::Shape::Text(t) if t.galley.text() == label => {
                                Some((t.pos + t.galley.size() / 2., item.clip_rect))
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("missing {label}"));
                    assert!(
                        pos.y + 19. <= clip.bottom(),
                        "{label} clipped at {pos:?}, {clip:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn initial_focus_reaches_the_field_on_the_first_open() {
        let ctx = Context::default();
        ui_theme::install_fonts(&ctx);
        let mut value = String::new();
        for now in [0., 0.1, 0.2] {
            let mut input = egui::RawInput {
                time: Some(now),
                ..Default::default()
            };
            if now == 0.2 {
                input.events.push(egui::Event::Text("7".into()));
            }
            let _ = ctx.run(input, |ctx| {
                begin(ctx, false);
                show(
                    ctx,
                    "jump",
                    &Palette::mihon_dark(),
                    400.,
                    "Go to page",
                    |ui, first| {
                        let edit = ui.text_edit_singleline(&mut value);
                        if first {
                            edit.request_focus();
                        }
                    },
                );
                finish(ctx);
            });
        }
        assert_eq!(value, "7");
    }

    #[test]
    fn escape_cancels_and_blocks_background_only_until_exit_finishes() {
        for reduced in [false, true] {
            let ctx = Context::default();
            ui_theme::install_fonts(&ctx);
            frame(&ctx, 0., vec![], reduced, true);
            frame(&ctx, 0.2, vec![], reduced, true);
            let escape = egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            };
            assert_eq!(
                frame(&ctx, 0.3, vec![escape], reduced, true),
                (true, false, true)
            );
            assert_eq!(
                frame(&ctx, 0.35, vec![], reduced, false),
                (!reduced, false, false)
            );
            frame(&ctx, 0.5, vec![], reduced, false);
            assert!(!frame(&ctx, 0.6, vec![], reduced, false).0);
        }
    }

    #[test]
    fn only_an_outside_click_dismisses_without_confirming() {
        let ctx = Context::default();
        ui_theme::install_fonts(&ctx);
        frame(&ctx, 0., vec![], false, true);
        frame(&ctx, 0.2, vec![], false, true);
        for (n, pos) in [egui::pos2(400., 300.), egui::pos2(12., 12.)]
            .into_iter()
            .enumerate()
        {
            let click = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            let time = 0.3 + n as f64;
            frame(
                &ctx,
                time,
                vec![egui::Event::PointerMoved(pos), click(true)],
                false,
                true,
            );
            assert_eq!(
                frame(&ctx, time + 0.1, vec![click(false)], false, true),
                (true, false, n == 1)
            );
        }
    }
}
