//! Interactive captcha overlay drawn inside the mikeyomi window.
//!
//! While an extension's WebView captcha dialog is shown (e.g. Cloudflare Turnstile asking for a
//! click), the embedded Suwayomi worker starts its offscreen CEF WebView and connects to the
//! localhost port opened here. It streams JPEG frames of the captcha HTML (cropped around the
//! Turnstile widget) and accepts `click <x> <y>` / `cancel` commands. No additional window or
//! application is opened: the overlay is rendered by egui on top of our own UI.

use eframe::egui;
use crate::ui_theme::{self, ButtonKind, Palette};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

struct Shared {
    active: bool,
    generation: u64,
    frame_jpeg: Option<Vec<u8>>,
    crop_x: f32,
    crop_y: f32,
    stream: Option<TcpStream>,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            active: false,
            generation: 0,
            frame_jpeg: None,
            crop_x: 0.0,
            crop_y: 0.0,
            stream: None,
        }
    }
}

static PORT: OnceLock<u16> = OnceLock::new();

/// Localhost port the worker connects to for the captcha overlay (None in CLI runs / on failure).
pub fn port() -> Option<u16> {
    PORT.get().copied()
}

pub struct CaptchaUi {
    shared: Arc<Mutex<Shared>>,
    texture: Option<egui::TextureHandle>,
    seen_generation: u64,
    cancel_sent: bool,
}

/// Starts the captcha overlay listener on an ephemeral localhost port.
pub fn start(ctx: egui::Context) -> CaptchaUi {
    let shared = Arc::new(Mutex::new(Shared::default()));
    let listener = match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("[mikeyomi] captcha overlay disabled: cannot bind localhost socket: {error}");
            return CaptchaUi {
                shared,
                texture: None,
                seen_generation: 0,
                cancel_sent: false,
            };
        }
    };
    if let Ok(address) = listener.local_addr() {
        let _ = PORT.set(address.port());
    }
    let shared_for_thread = shared.clone();
    thread::spawn(move || {
        for connection in listener.incoming().flatten() {
            let shared = shared_for_thread.clone();
            let ctx = ctx.clone();
            thread::spawn(move || handle_connection(connection, shared, ctx));
        }
    });
    CaptchaUi {
        shared,
        texture: None,
        seen_generation: 0,
        cancel_sent: false,
    }
}

fn handle_connection(mut connection: TcpStream, shared: Arc<Mutex<Shared>>, ctx: egui::Context) {
    let _ = connection.set_nodelay(true);
    let write_stream = connection.try_clone().ok();
    {
        let mut state = shared.lock().unwrap();
        state.stream = write_stream;
        state.active = true;
        state.frame_jpeg = None;
        state.generation = state.generation.wrapping_add(1);
    }
    ctx.request_repaint();
    loop {
        let mut len_buf = [0u8; 4];
        if connection.read_exact(&mut len_buf).is_err() {
            break;
        }
        let len = u32::from_be_bytes(len_buf) as usize;
        if !(17..=16 * 1024 * 1024).contains(&len) {
            break;
        }
        let mut payload = vec![0u8; len];
        if connection.read_exact(&mut payload).is_err() {
            break;
        }
        if payload[0] == 1 {
            let crop_x = i32::from_be_bytes([payload[1], payload[2], payload[3], payload[4]]) as f32;
            let crop_y = i32::from_be_bytes([payload[5], payload[6], payload[7], payload[8]]) as f32;
            let jpeg = payload[17..].to_vec();
            let mut state = shared.lock().unwrap();
            state.crop_x = crop_x;
            state.crop_y = crop_y;
            state.frame_jpeg = Some(jpeg);
            state.active = true;
            state.generation = state.generation.wrapping_add(1);
            drop(state);
            ctx.request_repaint();
        } else if payload[0] == 2 {
            break;
        }
    }
    let mut state = shared.lock().unwrap();
    state.active = false;
    state.frame_jpeg = None;
    state.stream = None;
    state.generation = state.generation.wrapping_add(1);
    drop(state);
    ctx.request_repaint();
}

impl CaptchaUi {
    pub fn is_active(&self) -> bool {
        self.shared.lock().map(|state| state.active).unwrap_or(false)
    }

    fn send(&self, command: &str) {
        let mut state = match self.shared.lock() {
            Ok(state) => state,
            Err(_) => return,
        };
        if let Some(stream) = state.stream.as_mut() {
            let _ = stream.write_all(command.as_bytes());
            let _ = stream.write_all(b"\n");
            let _ = stream.flush();
        }
    }

    /// Draws the overlay while a captcha is active. Returns true if it captured input.
    pub fn ui(&mut self, ctx: &egui::Context) -> bool {
        let (active, generation, frame, crop_x, crop_y) = {
            let state = match self.shared.lock() {
                Ok(state) => state,
                Err(_) => return false,
            };
            (
                state.active,
                state.generation,
                state.frame_jpeg.clone(),
                state.crop_x,
                state.crop_y,
            )
        };
        if !active {
            if self.texture.is_some() || self.cancel_sent || self.seen_generation != generation {
                self.texture = None;
                self.cancel_sent = false;
                self.seen_generation = generation;
                ctx.request_repaint();
            }
            return false;
        }
        if generation != self.seen_generation {
            self.seen_generation = generation;
            if let Some(jpeg) = frame {
                if let Ok(decoded) = image::load_from_memory(&jpeg) {
                    let rgba = decoded.to_rgba8();
                    let size = [rgba.width() as usize, rgba.height() as usize];
                    let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                    self.texture = Some(ctx.load_texture(
                        "captcha-overlay",
                        color,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
        }

        let pal = Palette::mikeyomi_dark();
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("captcha-backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(screen.size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(180));
            });

        let mut clicked: Option<(f32, f32)> = None;
        let mut cancel = false;
        egui::Area::new(egui::Id::new("captcha-overlay"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.surface_high)
                    .inner_margin(egui::Margin::symmetric(22.0, 18.0))
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        Palette::alpha(pal.outline_variant, 200),
                    ))
                    .rounding(egui::Rounding::same(20.0))
                    .show(ui, |ui| {
                        ui.set_max_width(560.0);
                        ui.label(
                            egui::RichText::new(crate::i18n::t("Doğrulama gerekli"))
                                .font(ui_theme::font_medium(20.0))
                                .color(pal.on_surface),
                        );
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(
                                    crate::i18n::t("Cloudflare Turnstile doğrulaması otomatik tamamlanıyor. Gerekirse aşağıdaki kutucuğa tıklayın."),
                                )
                                .font(ui_theme::font_regular(13.0))
                                .color(pal.on_surface_variant),
                            )
                            .wrap(),
                        );
                        ui.add_space(10.0);
                        if let Some(texture) = &self.texture {
                            let base = egui::vec2(
                                texture.size()[0] as f32,
                                texture.size()[1] as f32,
                            );
                            let scale = (600.0 / base.x).min(430.0 / base.y).min(1.0);
                            let size = base * scale;
                            ui.vertical_centered(|ui| {
                                let (rect, response) =
                                    ui.allocate_exact_size(size, egui::Sense::click());
                                ui.put(
                                    rect,
                                    egui::Image::new(egui::load::SizedTexture::new(
                                        texture.id(),
                                        size,
                                    )),
                                );
                                if response.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if response.clicked() {
                                    if let Some(pos) = response.interact_pointer_pos() {
                                        let rel = pos - rect.min;
                                        clicked = Some((rel.x / scale, rel.y / scale));
                                    }
                                }
                            });
                        } else {
                            ui.add_space(34.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    egui::RichText::new(crate::i18n::t("Doğrulama hazırlanıyor..."))
                                        .font(ui_theme::font_regular(14.0))
                                        .color(pal.on_surface_variant),
                                );
                            });
                            ui.add_space(34.0);
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if ui_theme::m3_button(
                                ui,
                                &pal,
                                ButtonKind::Tonal,
                                crate::i18n::t("İptal (Esc)"),
                                None,
                                true,
                            )
                            .clicked()
                            {
                                cancel = true;
                            }
                        });
                    });
            });

        if let Some((x, y)) = clicked {
            self.send(&format!("click {:.0} {:.0}", crop_x + x, crop_y + y));
        }
        if cancel || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if !self.cancel_sent {
                self.cancel_sent = true;
                self.send("cancel");
            }
        }
        true
    }
}
