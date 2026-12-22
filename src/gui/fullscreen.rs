//! Fullscreen reading: only the page is shown, and the bars slide in at the edge being pointed at.

use super::*;

/// How close to an edge the pointer brings a hidden bar in.
const REVEAL: f32 = 24.0;
/// Seconds without movement before the pointer is hidden.
const POINTER_IDLE: f64 = 2.0;

#[derive(Default)]
pub(super) struct Fullscreen {
    pub(super) on: bool,
    /// The window has actually become fullscreen, so leaving it from outside the app counts.
    entered: bool,
    header: bool,
    footer: bool,
    pointer_moved: f64,
}

/// Whether the bar at one edge is shown. `distance` is how far the pointer is from that edge.
fn bar_shown(shown: bool, distance: Option<f32>, height: f32, dragging: bool) -> bool {
    let reach = if shown { height } else { REVEAL };
    shown && dragging || distance.is_some_and(|distance| distance <= reach)
}

impl Fullscreen {
    /// Follows a window that the window manager took out of fullscreen.
    fn sync(&mut self, window: Option<bool>) {
        match window {
            Some(true) => self.entered = true,
            Some(false) if self.entered => *self = Self::default(),
            _ => {}
        }
    }
}

impl ReaderApp {
    pub(super) fn set_fullscreen(&mut self, ctx: &egui::Context, on: bool) {
        if self.fullscreen.on == on {
            return;
        }
        let now = ctx.input(|i| i.time);
        self.fullscreen = Fullscreen { on, pointer_moved: now, ..Default::default() };
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        self.reader_notice = on.then(|| {
            let hint = crate::trf!(
                "Tam ekrandan çıkmak için Esc veya F11",
                "Press Esc or F11 to leave fullscreen"
            );
            (hint, now + 2.5)
        });
    }

    pub(super) fn fullscreen_button(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, pal: &Palette) {
        let (icon, label) = if self.fullscreen.on {
            (Icon::FullscreenExit, crate::trf!("Tam ekrandan çık (F11)", "Leave fullscreen (F11)"))
        } else {
            (Icon::Fullscreen, crate::trf!("Tam ekran (F11)", "Fullscreen (F11)"))
        };
        if ui_theme::icon_button(ui, pal, icon, &label).clicked() {
            self.set_fullscreen(ctx, !self.fullscreen.on);
        }
    }

    /// Draws the bars over the page while the pointer is at their edge, and hides an idle pointer.
    pub(super) fn fullscreen_bars(&mut self, ctx: &egui::Context, pal: &Palette) {
        self.fullscreen.sync(ctx.input(|i| i.viewport().fullscreen));
        if !self.fullscreen.on {
            return;
        }
        let screen = ctx.screen_rect();
        let (pointer, moved, dragging, now) = ctx.input(|i| {
            (
                i.pointer.hover_pos(),
                i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_down(),
                i.pointer.any_down(),
                i.time,
            )
        });
        if moved {
            self.fullscreen.pointer_moved = now;
        }
        let edge = |distance: fn(egui::Rect, egui::Pos2) -> f32| pointer.map(|pos| distance(screen, pos));
        let top = edge(|screen, pos| pos.y - screen.top());
        let bottom = edge(|screen, pos| screen.bottom() - pos.y);
        self.fullscreen.header = bar_shown(self.fullscreen.header, top, READER_HEADER, dragging);
        self.fullscreen.footer = bar_shown(self.fullscreen.footer, bottom, READER_FOOTER, dragging);

        let time = if self.settings.reduce_motion { 0.0 } else { 0.12 };
        for (id, shown, height) in [
            ("fullscreen_header", self.fullscreen.header, READER_HEADER),
            ("fullscreen_footer", self.fullscreen.footer, READER_FOOTER),
        ] {
            let id = egui::Id::new(id);
            let slide = ctx.animate_bool_with_time(id, shown, time);
            if slide <= 0.0 {
                continue;
            }
            let header = height == READER_HEADER;
            let top = if header {
                screen.top() - height * (1.0 - slide)
            } else {
                screen.bottom() - height * slide
            };
            let rect = egui::Rect::from_min_size(
                egui::pos2(screen.left(), top),
                egui::vec2(screen.width(), height),
            );
            egui::Area::new(id)
                .order(egui::Order::Middle)
                .fixed_pos(rect.min)
                .constrain(false)
                .show(ctx, |ui| {
                    // Clicks between the buttons must not reach the page below.
                    ui.interact(rect, id.with("block"), egui::Sense::click_and_drag());
                    ui.painter().rect_filled(rect, 0.0, pal.surface_container);
                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(rect), |ui| {
                        if header {
                            self.reader_header(ui, ctx, pal);
                        } else {
                            self.reader_footer(ui, ctx, pal);
                        }
                    });
                });
        }

        let idle = now - self.fullscreen.pointer_moved;
        if self.fullscreen.header || self.fullscreen.footer || self.page_picker_open {
            return;
        }
        if idle >= POINTER_IDLE {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(POINTER_IDLE - idle));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_appear_at_the_edge_and_stay_while_used() {
        assert!(!bar_shown(false, Some(40.0), 54.0, false));
        assert!(bar_shown(false, Some(3.0), 54.0, false));
        assert!(bar_shown(true, Some(40.0), 54.0, false), "the pointer is still on the bar");
        assert!(!bar_shown(true, Some(80.0), 54.0, false));
        assert!(bar_shown(true, Some(80.0), 54.0, true), "dragging the page slider");
        assert!(!bar_shown(false, Some(80.0), 54.0, true));
        assert!(!bar_shown(true, None, 54.0, false), "the pointer left the window");
    }

    #[test]
    fn leaving_through_the_window_manager_ends_fullscreen_reading() {
        let mut state = Fullscreen { on: true, ..Default::default() };
        // The window takes a few frames to follow.
        state.sync(Some(false));
        assert!(state.on);
        state.sync(Some(true));
        state.sync(None);
        assert!(state.on);
        state.sync(Some(false));
        assert!(!state.on);
    }
}
