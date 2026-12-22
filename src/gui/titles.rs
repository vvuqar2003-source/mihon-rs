//! Follows titles by identity, because their index changes whenever the library is reloaded.

use super::*;

/// What a title is, independent of its position in `ReaderApp::mangas`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TitleId {
    Online { source: String, url: String, name: String },
    Local(PathBuf),
    /// Chapters that only exist as downloads ("İndirilenler").
    Downloaded(String),
}

impl MangaUi {
    pub(super) fn id(&self) -> TitleId {
        match (&self.online_source, &self.online_url) {
            (Some(source), Some(url)) if !url.is_empty() => TitleId::Online {
                source: source.clone(),
                url: url.clone(),
                name: self.name.clone(),
            },
            _ if !self.path.as_os_str().is_empty() => TitleId::Local(self.path.clone()),
            _ => TitleId::Downloaded(self.name.clone()),
        }
    }
}

/// Updates the details of a known title from a search result, which often lacks some of them.
/// The source's own description only stands in until there is a synopsis.
pub(super) fn fill_details(
    result: &SearchResult,
    source: &OnlineSource,
    author: &mut String,
    thumbnail: &mut String,
    description: &mut String,
) {
    if !result.author.trim().is_empty() {
        author.clone_from(&result.author);
    }
    if !result.thumbnail.trim().is_empty() {
        thumbnail.clone_from(&result.thumbnail);
    }
    if description.trim().is_empty() {
        description.clone_from(&source.description);
    }
}

impl ReaderApp {
    pub(super) fn find_title(&self, id: &TitleId) -> Option<usize> {
        self.mangas.iter().position(|manga| manga.id() == *id)
    }

    fn still_exists(&self, manga: &MangaUi) -> bool {
        manga.online_source.is_some()
            || manga.path.exists()
            || self.downloaded.keys().any(|(title, _)| *title == manga.name)
    }

    /// Next background result, without page images requested before a library reload.
    pub(super) fn next_message(&mut self) -> Option<ExtMsg> {
        let mut index = 0;
        while let Some(old) = self.stale_rx.get(index) {
            match old.try_recv() {
                Ok(ExtMsg::PageFetched { .. }) => {}
                Ok(message) => return Some(message),
                // Something started before the reload, such as a download, is still running.
                Err(mpsc::TryRecvError::Empty) => index += 1,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.stale_rx.remove(index);
                }
            }
        }
        self.ext_rx.try_recv().ok()
    }

    /// Carries the open title over from the `previous` list and points everything that is stored
    /// by index at the new positions. A title that is gone is closed.
    pub(super) fn keep_open_title(&mut self, ctx: &egui::Context, mut previous: Vec<MangaUi>) {
        let ids: Vec<TitleId> = previous.iter().map(MangaUi::id).collect();
        let open = self
            .selected_manga
            .filter(|&index| index < previous.len())
            .map(|index| previous.swap_remove(index));
        if let Some(open) = open {
            if let Some(index) = self.find_title(&open.id()) {
                self.mangas[index].chapters = open.chapters;
            } else if self.still_exists(&open) {
                self.mangas.push(open);
            }
        }
        let moved = |index: usize| ids.get(index).and_then(|id| self.find_title(id));
        let selected = self.selected_manga.and_then(moved);
        let library_confirm = self.library_confirm.and_then(moved);
        let batch_dialog = self.batch_dialog.and_then(moved);
        let batch_confirm = self
            .batch_confirm
            .and_then(|(index, limit)| Some((moved(index)?, limit)));
        let moved_chapter =
            |(index, chapter): (usize, usize)| Some((moved(index)?, chapter));
        let online_loading_chapters = self.online_loading_chapters.and_then(moved);
        let loading_pages = self.loading_pages.and_then(moved_chapter);
        let preloading_pages = self.preloading_pages.and_then(moved_chapter);
        let pending_history_open = self
            .pending_history_open
            .clone()
            .and_then(|(index, chapter, page)| Some((moved(index)?, chapter, page)));
        let moved_page =
            |(index, chapter, page): pages::PageKey| Some((moved(index)?, chapter, page));
        let preload_tried = self.preload_tried.and_then(moved_chapter);
        let current_key = self.current_key.and_then(moved_page);
        let fit_width_page = self.fit_width_page.and_then(moved_page);

        self.online_loading_chapters = online_loading_chapters;
        self.loading_pages = loading_pages;
        self.preloading_pages = preloading_pages;
        self.pending_history_open = pending_history_open;
        let (tx, rx) = mpsc::channel();
        self.ext_tx = tx;
        self.stale_rx.push(std::mem::replace(&mut self.ext_rx, rx));

        if self.selected_manga.is_some() && selected.is_none() {
            self.close_details(ctx);
            return;
        }
        self.selected_manga = selected;
        self.library_confirm = library_confirm;
        self.batch_dialog = batch_dialog;
        self.batch_confirm = batch_confirm;
        self.preload_tried = preload_tried;
        self.current_key = current_key;
        self.fit_width_page = fit_width_page;
        // Pages still being read answer with the old index, so they are requested again.
        self.page_cache.clear();
        self.webtoon.pending.clear();
        if self.reader_open && self.reading_mode != ReadingMode::Webtoon {
            if self.page_loading {
                self.page_loading = false;
                self.current_key = None;
                self.load_page(ctx);
            } else if self.current.is_some() {
                self.load_neighbours(ctx);
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::gui::tests::test_source;
    use std::ops::{Deref, DerefMut};

    /// A ReaderApp whose library, settings and downloads live in a directory of its own.
    pub(in crate::gui) struct TestApp {
        app: ReaderApp,
        ctx: egui::Context,
        dir: PathBuf,
    }

    impl Deref for TestApp {
        type Target = ReaderApp;
        fn deref(&self) -> &ReaderApp {
            &self.app
        }
    }

    impl DerefMut for TestApp {
        fn deref_mut(&mut self) -> &mut ReaderApp {
            &mut self.app
        }
    }

    impl Drop for TestApp {
        fn drop(&mut self) {
            crate::app_paths::TEST_DIR.with(|dir| dir.take());
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    impl TestApp {
        pub(in crate::gui) fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("mihon-titles-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("library")).unwrap();
            crate::app_paths::TEST_DIR.with(|cell| cell.replace(Some(dir.join("data"))));
            let ctx = egui::Context::default();
            let app = ReaderApp::new(&ctx, dir.join("library"), Vec::new());
            Self { app, ctx, dir }
        }

        /// Creates a folder with one two-page chapter.
        fn local_title(&self, parent: &str, name: &str) -> PathBuf {
            let title = self.dir.join(parent).join(name);
            fs::create_dir_all(title.join("Chapter 1")).unwrap();
            for page in ["1.png", "2.png"] {
                image::RgbaImage::new(2, 2)
                    .save(title.join("Chapter 1").join(page))
                    .unwrap();
            }
            title
        }

        fn drop_folder(&mut self, name: &str) {
            let path = self.local_title("dropped", name);
            let ctx = self.ctx.clone();
            assert_eq!(self.add_local_paths(&ctx, vec![path]), Ok(1));
        }

        fn add_online(&mut self, name: &str, chapters: Option<&[&str]>) -> usize {
            let manga = online(name, chapters);
            self.mangas.push(manga);
            self.mangas.len() - 1
        }

        pub(in crate::gui) fn save_online(&mut self, name: &str) {
            self.online_library.insert(
                name.into(),
                LibraryManga {
                    source_id: "src".into(),
                    online_url: format!("/{name}"),
                    author: "Author".into(),
                    thumbnail: String::new(),
                    description: "Synopsis".into(),
                    source_label: "Source".into(),
                    chapter_count: 7,
                    latest_chapter_seen: "Chapter 7".into(),
                    new_chapters: Vec::new(),
                },
            );
            let ctx = self.ctx.clone();
            self.reload_library(&ctx);
        }

        fn open_title(&self) -> Option<&str> {
            self.selected_manga.map(|index| self.mangas[index].name.as_str())
        }
    }

    fn online(name: &str, chapters: Option<&[&str]>) -> MangaUi {
        MangaUi {
            name: name.into(),
            path: PathBuf::new(),
            chapter_count: 0,
            chapters: chapters.map(|names| {
                names
                    .iter()
                    .map(|chapter| ChapterUi {
                        path: PathBuf::new(),
                        name: chapter.to_string(),
                        pages: vec![PageRef::Remote(String::new()); 5],
                        error: None,
                        online_url: Some(format!("/{name}/{chapter}")),
                        online_memo: String::new(),
                        pages_loaded: true,
                        volume: None,
                        number: None,
                        number_value: -1.0,
                    })
                    .collect()
            }),
            online_source: Some("src".into()),
            online_url: Some(format!("/{name}")),
            author: String::new(),
            thumbnail: String::new(),
            description: String::new(),
            source_label: "Source".into(),
        }
    }

    #[test]
    fn a_failed_source_save_leaves_the_chapter_unread_and_can_be_retried() {
        let mut app = TestApp::new("mark-source");
        let index = app.add_online("Online", Some(&["First"]));
        let path = history_meta_path().unwrap();
        fs::create_dir_all(&path).unwrap();
        assert!(app.mark_chapter(index, 0, true).is_err());
        assert!(app.progress.get("Online", "First").is_none());
        assert!(!app.history_meta.contains_key("Online"));
        fs::remove_dir(&path).unwrap();
        app.mark_chapter(index, 0, true).unwrap();
        assert_eq!(load_history_meta()["Online"].online_url, "/Online");
        assert!(progress_is_completed(Progress::load().get("Online", "First").unwrap()));
    }

    #[test]
    fn dropping_a_folder_keeps_the_open_title_and_its_reader() {
        // One title comes from a search only, the other is saved in the library.
        for saved in [false, true] {
            let mut app = TestApp::new(if saved { "drop-saved" } else { "drop" });
            if saved {
                app.save_online("Open");
                app.mangas[0].chapters = online("Open", Some(&["One", "Two"])).chapters;
                app.selected_manga = Some(0);
            } else {
                app.selected_manga = Some(app.mangas.len());
                app.add_online("Open", Some(&["One", "Two"]));
            }
            app.selected_chapter = Some(1);
            app.reader_open = true;
            app.page = 3;

            app.drop_folder("AAA");
            app.drop_folder("BBB");

            assert_eq!(app.open_title(), Some("Open"));
            assert_eq!(app.chapter().unwrap().name, "Two");
            assert_eq!(app.page, 3);
            assert!(app.reader_open);
            app.record_progress(3, 5);
            assert_eq!(app.progress.get("Open", "Two").unwrap().page, 3);
            assert_eq!(app.progress.entries.len(), 1);
            assert_eq!(app.mangas.iter().filter(|m| m.name == "Open").count(), 1);
        }
    }

    #[test]
    fn a_page_still_loading_is_requested_again_under_the_new_index() {
        let mut app = TestApp::new("page");
        let path = app.local_title("library", "Open");
        let ctx = app.ctx.clone();
        app.reload_library(&ctx);
        app.open_manga(&ctx, 0);
        app.open_chapter(&ctx, 0, 1);
        assert!(app.page_loading);
        app.drop_folder("AAA");
        assert_eq!(app.mangas[1].path, path);
        assert_eq!(app.selected_manga, Some(1));
        assert_eq!(app.current_key, Some((1, 0, 1)));
        assert!(app.page_loading);
    }

    fn chapters_done(manga: &MangaUi, chapters: Result<&[&str], &str>) -> ExtMsg {
        ExtMsg::ChaptersDone {
            title: manga.id(),
            result: chapters.map_err(str::to_string).map(|names| OnlineChapters {
                meta: None,
                chapters: names
                    .iter()
                    .map(|chapter| script::ScriptChapter {
                        name: chapter.to_string(),
                        url: format!("{}/{chapter}", manga.online_url.as_deref().unwrap()),
                        number: None,
                        volume: None,
                        memo: String::new(),
                    })
                    .collect(),
            }),
        }
    }

    #[test]
    fn a_chapter_list_from_before_a_reload_reaches_its_own_title() {
        let mut app = TestApp::new("late-chapters");
        app.save_online("Other");
        app.save_online("Zed");
        let open = app.mangas.iter().position(|m| m.name == "Zed").unwrap();
        app.selected_manga = Some(open);
        app.online_loading_chapters = Some(open);
        app.pending_history_open = Some((open, "Two".into(), 0));
        let answer = chapters_done(&app.mangas[open], Ok(&["One", "Two"]));
        let worker = app.ext_tx.clone();
        // "Other" now has the index of the open title.
        app.drop_folder("AAA");
        assert_eq!(app.mangas[open].name, "Other");
        worker.send(answer).unwrap();
        let ctx = app.ctx.clone();
        app.poll_extensions(&ctx);

        assert_eq!(app.online_loading_chapters, None);
        assert_eq!(app.pending_history_open, None);
        assert_eq!(app.chapter().unwrap().name, "Two");
        assert!(app.mangas[open].chapters.is_none());
        assert_eq!(app.online_library["Other"].chapter_count, 7);
        assert_eq!(app.online_library["Zed"].chapter_count, 2);
        assert_eq!(load_online_library()["Other"].latest_chapter_seen, "Chapter 7");
    }

    #[test]
    fn page_lists_and_images_from_before_a_reload_do_not_land_on_another_title() {
        let mut app = TestApp::new("late-pages");
        let other = app.add_online("Other", Some(&["One"]));
        let open = app.add_online("Open", Some(&["One"]));
        for index in [other, open] {
            let chapter = &mut app.mangas[index].chapters.as_mut().unwrap()[0];
            chapter.pages.clear();
            chapter.pages_loaded = false;
        }
        app.selected_manga = Some(open);
        app.selected_chapter = Some(0);
        app.reader_open = true;
        app.loading_pages = Some((open, 0));
        let answer = |app: &TestApp, index: usize, url: &str| ExtMsg::PagesDone {
            title: app.mangas[index].id(),
            chapter_idx: 0,
            chapter_url: url.into(),
            result: Ok(vec!["1".into(), "2".into(), "3".into()]),
        };
        let (dropped, moved) = (answer(&app, other, "/Other/One"), answer(&app, open, "/Open/One"));
        let wrong_chapter = answer(&app, open, "/Open/Renumbered");
        let worker = app.ext_tx.clone();
        app.drop_folder("AAA");
        app.drop_folder("BBB");
        let now = app.selected_manga.unwrap();
        assert_eq!(app.loading_pages, Some((now, 0)));
        let ctx = app.ctx.clone();

        worker.send(dropped).unwrap();
        worker.send(wrong_chapter).unwrap();
        app.poll_extensions(&ctx);
        assert!(app.chapter().unwrap().pages.is_empty());

        app.reading_mode = ReadingMode::Webtoon;
        worker.send(moved).unwrap();
        // An image read under the same index before the reload belongs to some other title.
        worker
            .send(ExtMsg::PageFetched {
                manga_idx: now,
                chapter_idx: 0,
                page: 2,
                result: Ok(egui::ColorImage::new([1, 1], egui::Color32::RED)),
            })
            .unwrap();
        app.poll_extensions(&ctx);
        assert_eq!(app.chapter().unwrap().pages.len(), 3);
        assert_eq!(app.loading_pages, None);
        assert!(app.webtoon.is_empty());
    }

    #[test]
    fn a_repeated_chapter_list_does_not_replace_the_one_being_read() {
        let mut app = TestApp::new("repeat");
        let index = app.add_online("Open", Some(&["One", "Two"]));
        app.selected_manga = Some(index);
        app.selected_chapter = Some(1);
        let answer = chapters_done(&app.mangas[index], Ok(&["One", "Two"]));
        app.ext_tx.send(answer).unwrap();
        let ctx = app.ctx.clone();
        app.poll_extensions(&ctx);
        assert_eq!(app.chapter().unwrap().pages.len(), 5);
    }

    /// Draws one frame and returns every text on it with its position.
    fn draw(
        app: &mut TestApp,
        events: Vec<egui::Event>,
        mut contents: impl FnMut(&mut ReaderApp, &mut egui::Ui, &egui::Context),
    ) -> Vec<(String, egui::Pos2)> {
        let ctx = app.ctx.clone();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 1000.))),
            events,
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| contents(app, ui, ctx));
        });
        let texts = output.shapes.into_iter().filter_map(|clipped| match clipped.shape {
            egui::Shape::Text(text) => Some((
                text.galley.text().to_owned(),
                text.pos + text.galley.size() / 2.,
            )),
            _ => None,
        });
        texts.collect()
    }

    fn draw_details(app: &mut TestApp, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
        let index = app.selected_manga.unwrap();
        draw(app, events, |app, ui, ctx| {
            if app.settings.desktop {
                app.desktop_details(ui, ctx, index);
            } else {
                app.manga_detail_screen(ui, ctx, index);
            }
        })
    }

    #[test]
    fn a_failed_chapter_list_can_be_retried_from_both_layouts() {
        for desktop in [false, true] {
            let mut app = TestApp::new(if desktop { "retry-desktop" } else { "retry" });
            app.settings.desktop = desktop;
            app.save_online("Saved");
            let ctx = app.ctx.clone();
            // The source is not installed.
            app.open_manga(&ctx, 0);
            let error = app.page_error.clone().unwrap();
            assert!(app.mangas[0].chapters.is_none());
            assert_eq!(app.mangas[0].chapter_count, 7);

            draw_details(&mut app, vec![]);
            let texts = draw_details(&mut app, vec![]);
            assert!(texts.iter().any(|(text, _)| *text == error));
            assert_eq!(app.online_loading_chapters, None, "asked again without a click");

            app.online_sources = vec![test_source("src", "en", None)];
            let button = crate::trf!("Yeniden dene", "Try again");
            let at = texts.iter().find(|(text, _)| *text == button).unwrap().1;
            let click = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            draw_details(&mut app, vec![egui::Event::PointerMoved(at), click(true)]);
            draw_details(&mut app, vec![click(false)]);
            assert_eq!(app.online_loading_chapters, Some(0));
            assert_eq!(app.page_error, None);

            let answer = chapters_done(&app.mangas[0], Err("offline"));
            app.ext_tx.send(answer).unwrap();
            app.poll_extensions(&ctx);
            assert!(app.page_error.is_some());
            assert!(app.mangas[0].chapters.is_none());
            assert_eq!(app.mangas[0].chapter_count, 7);

            // Leaving and opening the title again asks the source again.
            app.close_details(&ctx);
            app.open_manga(&ctx, 0);
            assert_eq!(app.online_loading_chapters, Some(0));
        }
    }

    fn found(title: &str, author: &str) -> SearchResult {
        SearchResult {
            url: format!("/{title}"),
            title: title.into(),
            thumbnail: String::new(),
            author: author.into(),
        }
    }

    #[test]
    fn global_results_open_through_their_own_source_after_the_list_changes() {
        let mut app = TestApp::new("global");
        app.online_sources = vec![test_source("b", "en", None), test_source("c", "en", None)];
        app.settings.reading_languages = Some(vec!["en".into()]);
        app.global_query = "query".into();
        let ctx = app.ctx.clone();
        app.start_global_search(&ctx);
        assert!(app.global_searching);
        // An extension is installed before the last answer arrives.
        app.online_sources.insert(0, test_source("a", "en", None));
        // The searches themselves fail, as the test sources have no script.
        while app.global_searching {
            let message = app.ext_rx.recv().unwrap();
            app.ext_tx.send(message).unwrap();
            app.poll_extensions(&ctx);
        }
        for done in &mut app.global_results {
            done.result = Ok(vec![found(&format!("Via {}", done.source_id), "")]);
        }

        let mut at = egui::Pos2::ZERO;
        for step in 0..4 {
            let click = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let events = match step {
                2 => vec![egui::Event::PointerMoved(at), click(true)],
                3 => vec![click(false)],
                _ => vec![],
            };
            let texts = draw(&mut app, events, |app, ui, ctx| {
                let pal = app.pal();
                app.browse_global_results_ui(ui, ctx, &pal);
            });
            if step == 1 {
                let title = texts.iter().find(|(text, _)| text == "Via c");
                at = title.unwrap().1;
            }
        }
        let opened = &app.mangas[app.selected_manga.unwrap()];
        assert_eq!(opened.name, "Via c");
        assert_eq!(opened.online_source.as_deref(), Some("c"));
    }

    #[test]
    fn opening_a_library_title_from_search_keeps_its_saved_details() {
        let mut app = TestApp::new("details");
        app.save_online("Saved");
        app.online_library.get_mut("Saved").unwrap().thumbnail = "cover.jpg".into();
        let ctx = app.ctx.clone();
        app.reload_library(&ctx);
        let mut source = test_source("src", "en", None);
        source.description = "What the extension does".into();
        app.online_sources = vec![source];
        app.online_source = Some(0);

        app.open_online_manga(&ctx, &found("Saved", ""));
        let shown = &app.mangas[0];
        assert_eq!((&*shown.author, &*shown.thumbnail), ("Author", "cover.jpg"));
        assert_eq!(shown.description, "Synopsis");
        assert_eq!(shown.chapter_count, 7);
        let stored = &load_online_library()["Saved"];
        assert_eq!((&*stored.author, &*stored.thumbnail), ("Author", "cover.jpg"));
        assert_eq!(stored.description, "Synopsis");

        app.open_online_manga(&ctx, &found("Saved", "New author"));
        assert_eq!(app.mangas[0].author, "New author");
        assert_eq!(load_online_library()["Saved"].author, "New author");
    }

    #[test]
    fn history_opens_the_download_at_its_own_page_when_the_source_fails() {
        // The request fails, the source is missing, or the list no longer has the chapter.
        for case in ["fails", "missing", "renamed"] {
            let mut app = TestApp::new(&format!("history-{case}"));
            app.save_online("Saved");
            for chapter in ["One", "Two"] {
                // Any folder of images reads like a downloaded archive.
                let title = app.local_title("archives", chapter);
                app.downloaded
                    .insert(("Saved".into(), chapter.into()), title.join("Chapter 1"));
            }
            app.progress.set("Saved", "One", 1, 2);
            // "Two" was read last.
            app.progress.set("Saved", "Two", 1, 2);
            app.progress
                .entries
                .get_mut(&("Saved".into(), "Two".into()))
                .unwrap()
                .at += 1000;
            let ctx = app.ctx.clone();
            if case != "missing" {
                app.online_sources = vec![test_source("src", "en", None)];
            }

            app.resume_history_entry(&ctx, "Saved", "One", 1);
            if case != "missing" {
                assert!(!app.reader_open, "the full chapter list comes first");
                let answer: Result<&[&str], &str> =
                    if case == "fails" { Err("offline") } else { Ok(&["Renamed"]) };
                // Only this answer counts, not the one of the real request.
                let (tx, rx) = mpsc::channel();
                app.ext_rx = rx;
                tx.send(chapters_done(&app.mangas[0], answer)).unwrap();
                app.poll_extensions(&ctx);
            }

            assert!(app.reader_open, "{case}");
            assert_eq!(app.chapter().unwrap().name, "One");
            assert_eq!(app.chapter().unwrap().pages.len(), 2);
            assert_eq!(app.page, 1, "{case}");
            assert_eq!(app.page_error, None);
        }
    }

    #[test]
    fn a_title_that_is_gone_is_closed() {
        let mut app = TestApp::new("gone");
        let path = app.local_title("library", "Open");
        let ctx = app.ctx.clone();
        app.reload_library(&ctx);
        app.open_manga(&ctx, 0);
        app.open_chapter(&ctx, 0, 0);
        fs::remove_dir_all(path).unwrap();
        app.drop_folder("AAA");
        assert_eq!(app.open_title(), None);
        assert!(!app.reader_open);
        assert!(app.chapter().is_none());
    }
}
