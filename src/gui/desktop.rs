//! Optional desktop layout. The reader, catalog and library state live in ReaderApp.
use super::*;
use egui::{vec2, Align, Align2, Color32, Context, Layout, Rect, RichText, ScrollArea, Sense, Ui};
use ui_theme::{font_bold, font_medium, font_regular, icon_button, m3_button, paint_icon};

mod addons;
mod catalog;
mod continuation;
mod library;
mod empty;
mod history;
pub(super) mod details;
mod reading;
mod options;
mod preferences;

#[derive(Default)]
pub(super) struct Desktop {
    pub preferences: usize,
    library: library::LibraryView,
    focus_files: Option<f64>,
    carousel: continuation::Carousel,
    language_open: bool,
    route: Option<Route>,
    pub chapters: details::ChapterList,
    oldest_first: bool,
    changed_at: f64,
    pane_changed_at: f64,
    history_query: String,
    history_view: history::HistoryView,
    history_sections: HashMap<String, history::Expansion>,
    collapsed: bool,
    pub extensions_page: Option<ExtensionsPage>,
    flags: Option<egui::TextureHandle>,
    installed_filter: PackageFilter,
    catalog_filter: PackageFilter,
    reset_packages: bool,
    repo_filter: addons::filters::RepoFilter,
    pub adding_repo: bool,
    pub reader_settings_open: bool,
}

#[derive(Default)]
pub(super) struct DetailActions {
    pub open: Option<(usize, usize)>,
    pub download: Option<usize>,
    pub delete: Option<usize>,
    pub translate: Option<usize>,
    pub delete_translation: Option<usize>,
    pub add: bool,
    pub remove: bool,
    pub delete_all: bool,
}

#[derive(PartialEq)]
struct Route {
    tab: Tab,
    page: MorePage,
    source: Option<usize>,
    title: Option<usize>,
    extensions: bool,
}

pub(super) fn tr(turkish: &'static str, english: &'static str) -> &'static str {
    if crate::i18n::is_english() {
        english
    } else {
        turkish
    }
}

pub(super) fn palette(settings: &AppSettings) -> Palette {
    colors(settings, settings.dark_theme)
}

pub(super) fn reader_palette(settings: &AppSettings) -> Palette {
    colors(settings, true)
}

fn colors(settings: &AppSettings, dark: bool) -> Palette {
    let mut p = Palette::for_theme(dark, settings.accent, settings.oled_black);
    if !settings.desktop {
        return p;
    }
    p.desktop = true;
    let rgb = Color32::from_rgb;
    if dark {
        p.surface = if settings.oled_black {
            Color32::BLACK
        } else {
            rgb(19, 20, 25)
        };
        p.surface_container = if settings.oled_black {
            rgb(13, 13, 16)
        } else {
            rgb(27, 28, 35)
        };
        p.on_surface = rgb(244, 244, 250);
        p.on_surface_variant = rgb(174, 175, 191);
        p.outline_variant = rgb(54, 55, 66);
    } else {
        p.surface = rgb(251, 251, 254);
        p.surface_container = rgb(240, 241, 247);
        p.on_surface = rgb(28, 29, 38);
        p.on_surface_variant = rgb(83, 85, 101);
        p.outline_variant = rgb(218, 219, 230);
    }
    p.background = p.surface;
    p.surface_low = Palette::mix(p.surface, p.on_surface, 0.035);
    p.surface_high = Palette::mix(p.surface, p.on_surface, 0.07);
    p.surface_highest = Palette::mix(p.surface, p.on_surface, 0.11);
    p.primary_container = Palette::mix(p.surface_container, p.primary, 0.16);
    p.on_primary_container = p.primary;
    p
}

// Change paint only: the header, scroll origin, and pointer targets never move.
impl Desktop {
    pub(super) fn reset_continue(&mut self) {
        self.carousel = continuation::Carousel::default();
    }
}

fn fade(ui: &mut Ui, started: f64, reduce: bool) {
    if reduce {
        return;
    }
    let t = ((ui.input(|i| i.time) - started) / 0.16).clamp(0., 1.) as f32;
    if t < 1. {
        ui.multiply_opacity(1. - 0.46 * (1. - t).powi(3));
        ui.ctx().request_repaint();
    }
}

fn clipped(ui: &Ui, at: egui::Pos2, width: f32, name: &str, font: egui::FontId, color: Color32) {
    let label = ui_theme::ellipsize(ui.ctx(), name, &font, width.max(10.));
    let truncated = label != name;
    let rect = ui
        .painter()
        .text(at, Align2::LEFT_CENTER, label, font, color);
    if truncated {
        ui.interact(
            rect,
            ui.id().with(("full", at.x.to_bits(), at.y.to_bits())),
            Sense::hover(),
        )
        .on_hover_text(name);
    }
}

fn text(ui: &mut Ui, s: &str, size: f32, color: Color32) {
    ui.label(RichText::new(s).font(font_regular(size)).color(color));
}

fn tab(ui: &mut Ui, p: &Palette, label: &str, active: bool, reduce: bool) -> bool {
    let font = font_medium(14.);
    let width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), p.on_surface)
        .size()
        .x
        + 12.;
    let (rect, r) = ui.allocate_exact_size(vec2(width, 37.), Sense::click());
    let amount = if reduce {
        active as u8 as f32
    } else {
        ui.ctx().animate_bool_with_time(r.id, active, 0.14)
    };
    let color = if active {
        p.primary
    } else if r.hovered() {
        p.on_surface
    } else {
        p.on_surface_variant
    };
    ui.painter().text(
        rect.center() - vec2(0., 2.),
        Align2::CENTER_CENTER,
        label,
        font,
        color,
    );
    if amount > 0. {
        ui.painter().rect_filled(
            Rect::from_center_size(
                rect.center_bottom() - vec2(0., 1.5),
                vec2(width * amount, 3.),
            ),
            2.,
            p.primary,
        );
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn divider(ui: &mut Ui, p: &Palette) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
    ui.painter().rect_filled(r, 0., p.outline_variant);
}

impl Desktop {
    pub(super) fn reset_history(&mut self) {
        self.history_query.clear();
        self.history_sections.clear();
    }
}

fn nav_item(
    ui: &mut Ui,
    p: &Palette,
    icon: Icon,
    texture: Option<&egui::TextureHandle>,
    label: &str,
    active: bool,
    reduce: bool,
) -> bool {
    let (r, res) = ui.allocate_exact_size(vec2(ui.available_width(), 39.), Sense::click());
    let hover = if reduce {
        res.hovered() as u8 as f32
    } else {
        ui.ctx().animate_bool_with_time(res.id, res.hovered(), 0.12)
    };
    let bg = if active {
        p.primary_container
    } else {
        Palette::mix(p.surface_container, p.surface_highest, hover)
    };
    let fg = if active {
        p.primary
    } else if res.hovered() {
        p.on_surface
    } else {
        p.on_surface_variant
    };
    ui.painter().rect_filled(r, 7., bg);
    let area = Rect::from_center_size(r.left_center() + vec2(21., 0.), vec2(20., 20.));
    if texture.is_some() {
        ui_theme::paint_extension_icon(ui, p, area, texture, 4.)
    } else {
        paint_icon(ui.painter(), area, icon, fg, 1.8)
    }
    if r.width() > 80. {
        let font = if active {
            font_medium(14.)
        } else {
            font_regular(15.)
        };
        let visible = ui_theme::ellipsize(ui.ctx(), label, &font, r.width() - 50.);
        ui.painter().text(
            r.left_center() + vec2(42., 0.),
            Align2::LEFT_CENTER,
            visible,
            font,
            fg,
        );
    }
    res.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
        .clicked()
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum ExtensionsPage {
    Installed,
    Catalog,
    Repositories,
}

impl ReaderApp {
    pub(super) fn extensions_tabs(&mut self, ui: &mut Ui, p: &Palette) -> ExtensionsPage {
        use ExtensionsPage::*;
        let page = self
            .desktop
            .extensions_page
            .get_or_insert(if !self.installed.is_empty() {
                Installed
            } else if self.repos.is_empty() {
                Repositories
            } else {
                Catalog
            });
        ui.horizontal_wrapped(|ui| {
            for (value, name) in [
                (Installed, crate::i18n::t("Yüklü")),
                (Catalog, tr("Katalog", "Catalog")),
                (Repositories, crate::i18n::t("Depolar")),
            ] {
                if tab(ui, p, name, value == *page, self.settings.reduce_motion) && *page != value {
                    *page = value;
                    self.desktop.pane_changed_at = ui.input(|i| i.time);
                    self.ext_lang_open = false;
                }
            }
        });
        divider(ui, p);
        ui.add_space(8.);
        fade(
            ui,
            self.desktop.pane_changed_at,
            self.settings.reduce_motion,
        );
        if let Some((message, error)) = &self.ext_status {
            text(ui, message, 14., if *error { p.error } else { p.primary })
        }
        if *page != Repositories {
            if !self.repo_errors.is_empty() {
                text(
                    ui,
                    tr(
                        "Depolar yüklenemedi. Ayrıntılar için Depolar sekmesine bakın.",
                        "Some catalogs failed to load. See Repositories for details.",
                    ),
                    14.,
                    p.error,
                )
            }
        }
        *page
    }
}

impl ReaderApp {
    pub(super) fn navigate(
        &mut self,
        ctx: &Context,
        tab: Tab,
        page: MorePage,
        source: Option<usize>,
    ) {
        self.pending_history_open = None;
        if self.selected_manga.is_some() {
            self.close_details(ctx)
        }
        self.history_error = None;
        self.key_capture = None;
        self.browse_extensions_open = false;
        self.browse_lang_open = false;
        self.ext_lang_open = false;
        self.desktop.language_open = false;
        self.tab = tab;
        self.more_page = page;
        if tab == Tab::Browse {
            if let Some(i) = source {
                if self.online_source != source {
                    self.select_source(ctx, i)
                }
            } else {
                self.online_source = None;
                self.refresh_apk_sources(ctx);
            }
        }
    }

    fn busy(&self) -> bool {
        self.updates_checking
            || self.online_searching
            || self.global_searching
            || self.feeds.loading()
            || self.online_loading_chapters.is_some()
            || self.loading_pages.is_some()
            || self.page_loading
            || !self.installing.is_empty()
            || !self.repo_loading.is_empty()
            || !self.apk_listing.is_empty()
            || !self.download_active.is_empty()
    }

    pub(super) fn desktop_nav(&mut self, ctx: &Context, blocked: bool) {
        if self.desktop.route.is_none() {
            self.refresh_apk_sources(ctx);
        }
        let p = self.pal();
        let small = ctx.screen_rect().width() < 940.;
        let narrow = small || self.desktop.collapsed;
        let reduce = self.settings.reduce_motion;
        let mut target = None;
        egui::SidePanel::left("desktop_nav")
            .resizable(false)
            .exact_width(if narrow { 64. } else { 222. })
            .show_separator_line(false)
            .frame(
                egui::Frame::none()
                    .fill(p.surface_container)
                    .inner_margin(10.),
            )
            .show(ctx, |ui| {
                if blocked {
                    ui.disable();
                }
                ui.spacing_mut().item_spacing.y = 3.;
                let (r, res) = ui.allocate_exact_size(
                    vec2(ui.available_width(), 54.),
                    if small {
                        Sense::hover()
                    } else {
                        Sense::click()
                    },
                );
                let logo = self.app_logo(ctx);
                let size = if narrow { 40. } else { 46. };
                let center = if narrow {
                    r.center()
                } else {
                    r.left_center() + vec2(28., 0.)
                };
                ui.painter().image(
                    logo.id(),
                    Rect::from_center_size(center, vec2(size, size)),
                    Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                    Color32::WHITE,
                );
                if !reduce && self.busy() {
                    empty::turn_page(ui, center + vec2(0., 0.22 * size), size * 0.36, size * 0.11);
                }
                if !narrow {
                    ui.painter().text(
                        r.left_center() + vec2(62., -9.),
                        Align2::LEFT_CENTER,
                        "Mikeyomi",
                        font_bold(21.),
                        p.on_surface,
                    );
                    ui.painter().text(
                        r.left_center() + vec2(63., 12.),
                        Align2::LEFT_CENTER,
                        "Rust Edition",
                        font_regular(13.),
                        p.on_surface_variant,
                    );
                    paint_icon(
                        ui.painter(),
                        Rect::from_center_size(r.right_center() - vec2(18., 0.), vec2(16., 16.)),
                        Icon::Back,
                        p.on_surface_variant,
                        1.6,
                    );
                }
                if !small
                    && res
                        .on_hover_text(tr("Kenar çubuğunu değiştir", "Toggle sidebar"))
                        .clicked()
                {
                    self.desktop.collapsed = !self.desktop.collapsed
                }
                ui.add_space(8.);
                let footer = if ui.available_height() > 280. {
                    91.
                } else {
                    0.
                };
                ScrollArea::vertical()
                    .id_salt("nav_links")
                    .max_height(ui.available_height() - footer)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let pending = self.pending_update_count();
                        for (icon, label, tab, page) in [
                            (
                                Icon::MenuBook,
                                crate::i18n::t("Kitaplık"),
                                Tab::Library,
                                MorePage::Root,
                            ),
                            (
                                Icon::History,
                                crate::i18n::t("Geçmiş"),
                                Tab::History,
                                MorePage::Root,
                            ),
                            (
                                Icon::Updates,
                                crate::i18n::t("Güncellemeler"),
                                Tab::Updates,
                                MorePage::Root,
                            ),
                            (
                                Icon::Download,
                                crate::i18n::t("İndirilenler"),
                                Tab::More,
                                MorePage::Downloads,
                            ),
                            (
                                Icon::Explore,
                                tr("Keşfet", "Discover"),
                                Tab::Browse,
                                MorePage::Root,
                            ),
                            (
                                Icon::Extension,
                                crate::i18n::t("Uzantılar"),
                                Tab::More,
                                MorePage::Extensions,
                            ),
                        ] {
                            let active = self.tab == tab
                                && match tab {
                                    Tab::Browse => {
                                        self.online_source.is_none() && !self.browse_extensions_open
                                    }
                                    Tab::More => self.more_page == page,
                                    _ => true,
                                };
                            let counted;
                            let label = if tab == Tab::Updates && pending > 0 {
                                counted = format!("{label}  ({pending})");
                                &counted
                            } else {
                                label
                            };
                            if nav_item(ui, &p, icon, None, label, active, reduce) {
                                target = Some((tab, page, None))
                            }
                        }
                        ui.add_space(10.);
                        divider(ui, &p);
                        ui.add_space(8.);
                        if !narrow {
                            ui.horizontal(|ui| {
                                ui.add_space(9.);
                                text(ui, tr("Kaynaklar", "Sources"), 13., p.on_surface_variant);
                            });
                            ui.add_space(3.);
                        }
                        let languages = self.settings.reading_languages();
                        for i in 0..self.online_sources.len() {
                            let source = &self.online_sources[i];
                            if !language_matches(&languages, &source.lang) {
                                continue;
                            }
                            let name = display_source_name(&source.name);
                            let name = if languages.len() == 1 {
                                name.rsplit_once(" (")
                                    .map_or(name.as_str(), |(base, _)| base)
                            } else {
                                &name
                            };
                            let texture = match &source.kind {
                                OnlineSourceKind::Apk { pkg, .. } => {
                                    self.extension_icon_texture(ctx, &pkg.clone(), None)
                                }
                                _ => None,
                            };
                            if nav_item(
                                ui,
                                &p,
                                Icon::Cloud,
                                texture.as_ref(),
                                name,
                                self.tab == Tab::Browse && self.online_source == Some(i),
                                reduce,
                            ) {
                                target = Some((Tab::Browse, MorePage::Root, Some(i)));
                            }
                        }
                        if footer == 0. {
                            target = target.or_else(|| self.nav_footer(ui, &p))
                        }
                    });
                if footer > 0. {
                    target = target.or_else(|| self.nav_footer(ui, &p))
                }
            });
        if let Some((tab, page, source)) = target {
            self.navigate(ctx, tab, page, source)
        }
    }

    fn nav_footer(&self, ui: &mut Ui, p: &Palette) -> Option<(Tab, MorePage, Option<usize>)> {
        divider(ui, p);
        for (icon, label, page) in [
            (
                Icon::Settings,
                crate::i18n::t("Ayarlar"),
                MorePage::Settings,
            ),
            (Icon::Info, crate::i18n::t("Hakkında"), MorePage::About),
        ] {
            if nav_item(
                ui,
                p,
                icon,
                None,
                label,
                self.tab == Tab::More && self.more_page == page,
                self.settings.reduce_motion,
            ) {
                return Some((Tab::More, page, None));
            }
        }
        None
    }

    pub(super) fn desktop_transition(&mut self, ui: &mut Ui) {
        let route = Route {
            tab: self.tab,
            page: self.more_page,
            source: self.online_source,
            title: self.selected_manga,
            extensions: self.browse_extensions_open,
        };
        let now = ui.input(|i| i.time);
        if self.desktop.route.as_ref() != Some(&route) {
            self.desktop.route = Some(route);
            self.desktop.changed_at = now;
        }
        fade(ui, self.desktop.changed_at, self.settings.reduce_motion);
    }
}

pub(super) enum Shelf<'a> {
    Library(&'a [usize], &'a HashMap<usize, (String, ProgressEntry)>),
    Catalog(&'a [SearchResult], usize),
}

impl ReaderApp {
    pub(super) fn empty_library(&mut self, ui: &mut Ui, ctx: &Context, p: &Palette) {
        self.empty_state(
            ui,
            p,
            Icon::MenuBook,
            crate::i18n::t("Kitaplığınız boş"),
            tr(
                "Bir kaynaktan seri ekleyin veya dosyaları buraya sürükleyin.",
                "Save a series from a source or drop local files here.",
            ),
        );
        ui.vertical_centered(|ui| {
            ui.add_space(14.);
            if m3_button(
                ui,
                p,
                ButtonKind::Filled,
                tr("Kaynaklara göz at", "Browse sources"),
                Some(Icon::Explore),
                true,
            )
            .clicked()
            {
                self.navigate(ctx, Tab::Browse, MorePage::Root, None);
            }
        });
    }
}
