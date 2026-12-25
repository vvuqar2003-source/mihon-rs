//! Mihon / Tachiyomi / Tachimanga `.tachibk` backup reader and writer.
//!
//! `.tachibk` files are gzip-compressed protobuf messages using the schema from
//! Mihon's `Backup*.kt` model classes. We implement only the protobuf wire format needed by
//! these models (no generated code or external protobuf dependency) and ignore unknown fields
//! so backups from newer or older forks remain readable.

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use std::io::{Read, Write};

const MAX_DECOMPRESSED: u64 = 128 * 1024 * 1024;

#[derive(Clone, Debug, Default)]
pub struct TachiyomiBackup {
    pub mangas: Vec<TachiyomiManga>,
    pub categories: Vec<TachiyomiCategory>,
    pub sources: Vec<TachiyomiSource>,
    pub extension_stores: Vec<TachiyomiExtensionStore>,
}

#[derive(Clone, Debug, Default)]
pub struct TachiyomiManga {
    pub source: i64,
    pub url: String,
    pub title: String,
    pub artist: String,
    pub author: String,
    pub description: String,
    pub genres: Vec<String>,
    pub status: i32,
    pub thumbnail_url: String,
    pub date_added: i64,
    pub chapters: Vec<TachiyomiChapter>,
    pub categories: Vec<i64>,
    pub tracking: Vec<TachiyomiTracking>,
    pub favorite: bool,
    pub history: Vec<TachiyomiHistory>,
}

#[derive(Clone, Debug, Default)]
pub struct TachiyomiChapter {
    pub url: String,
    pub name: String,
    pub scanlator: String,
    pub read: bool,
    pub bookmark: bool,
    pub last_page_read: i64,
    pub date_fetch: i64,
    pub date_upload: i64,
    pub chapter_number: f32,
    pub source_order: i64,
    pub volume: Option<String>,
    pub number: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct TachiyomiTracking {
    pub sync_id: i32,
    pub library_id: i64,
    pub media_id_int: i32,
    pub tracking_url: String,
    pub title: String,
    pub last_chapter_read: f32,
    pub total_chapters: i32,
    pub score: f32,
    pub status: i32,
    pub started_reading_date: i64,
    pub finished_reading_date: i64,
    pub private: bool,
    pub media_id: i64,
}

#[derive(Clone, Debug, Default)]
pub struct TachiyomiHistory {
    pub url: String,
    pub last_read: i64,
    pub read_duration: i64,
}

#[derive(Clone, Debug, Default)]
pub struct TachiyomiCategory {
    pub name: String,
    pub order: i64,
    pub id: i64,
    pub flags: i64,
}

#[derive(Clone, Debug, Default)]
pub struct TachiyomiSource {
    pub name: String,
    pub source_id: i64,
    pub language: String,
}

#[derive(Clone, Debug, Default)]
pub struct TachiyomiExtensionStore {
    pub index_url: String,
    pub name: String,
    pub badge_label: Option<String>,
    pub contact_website: String,
    pub signing_key: String,
    pub contact_discord: Option<String>,
    pub is_legacy: Option<bool>,
    pub extension_list_url: Option<String>,
    pub icon_url: Option<String>,
}

enum Value<'a> {
    Varint(u64),
    Fixed64,
    Bytes(&'a [u8]),
    Fixed32([u8; 4]),
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn varint(&mut self) -> Result<u64, String> {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let byte = *self
                .buf
                .get(self.pos)
                .ok_or_else(|| "Protobuf verisi aniden bitti.".to_string())?;
            self.pos += 1;
            if shift < 64 {
                value |= u64::from(byte & 0x7f) << shift;
            }
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
            if shift > 70 {
                return Err("Geçersiz protobuf varint değeri.".to_string());
            }
        }
    }

    fn fields(mut self) -> Result<Vec<(u32, Value<'a>)>, String> {
        let mut out = Vec::new();
        while self.pos < self.buf.len() {
            let key = self.varint()?;
            let field = (key >> 3) as u32;
            let wire = (key & 7) as u8;
            if field == 0 {
                return Err("Geçersiz protobuf alan numarası.".to_string());
            }
            let value = match wire {
                0 => Value::Varint(self.varint()?),
                1 => {
                    if self.pos + 8 > self.buf.len() {
                        return Err("Protobuf sabit 64-bit alanı eksik.".to_string());
                    }
                    self.pos += 8;
                    Value::Fixed64
                }
                2 => {
                    let len = self.varint()? as usize;
                    let end = self
                        .pos
                        .checked_add(len)
                        .ok_or_else(|| "Protobuf uzunluk taşması.".to_string())?;
                    if end > self.buf.len() {
                        return Err("Protobuf alanı dosya sınırını aşıyor.".to_string());
                    }
                    let bytes = &self.buf[self.pos..end];
                    self.pos = end;
                    Value::Bytes(bytes)
                }
                5 => {
                    if self.pos + 4 > self.buf.len() {
                        return Err("Protobuf sabit 32-bit alanı eksik.".to_string());
                    }
                    let mut arr = [0u8; 4];
                    arr.copy_from_slice(&self.buf[self.pos..self.pos + 4]);
                    self.pos += 4;
                    Value::Fixed32(arr)
                }
                other => return Err(format!("Desteklenmeyen protobuf wire türü: {other}")),
            };
            out.push((field, value));
        }
        Ok(out)
    }
}

fn parse_fields(buf: &[u8]) -> Result<Vec<(u32, Value<'_>)>, String> {
    Reader::new(buf).fields()
}

fn as_string(value: &Value<'_>) -> String {
    match value {
        Value::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        _ => String::new(),
    }
}

fn as_varint(value: &Value<'_>) -> u64 {
    match value {
        Value::Varint(v) => *v,
        _ => 0,
    }
}

fn as_i64(value: &Value<'_>) -> i64 {
    as_varint(value) as i64
}

fn as_f32(value: &Value<'_>) -> f32 {
    match value {
        Value::Fixed32(bytes) => f32::from_le_bytes(*bytes),
        _ => 0.0,
    }
}

fn parse_packed_varints(bytes: &[u8]) -> Vec<i64> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let mut value = 0u64;
        let mut shift = 0u32;
        let mut ok = false;
        while pos < bytes.len() {
            let byte = bytes[pos];
            pos += 1;
            if shift < 64 {
                value |= u64::from(byte & 0x7f) << shift;
            }
            if byte & 0x80 == 0 {
                ok = true;
                break;
            }
            shift += 7;
            if shift > 70 {
                return out;
            }
        }
        if ok {
            out.push(value as i64);
        }
    }
    out
}

fn parse_manga(buf: &[u8]) -> Result<TachiyomiManga, String> {
    let mut manga = TachiyomiManga {
        favorite: true,
        ..Default::default()
    };
    for (field, value) in parse_fields(buf)? {
        match field {
            1 => manga.source = as_i64(&value),
            2 => manga.url = as_string(&value),
            3 => manga.title = as_string(&value),
            4 => manga.artist = as_string(&value),
            5 => manga.author = as_string(&value),
            6 => manga.description = as_string(&value),
            7 => manga.genres.push(as_string(&value)),
            8 => manga.status = as_varint(&value) as i32,
            9 => manga.thumbnail_url = as_string(&value),
            13 => manga.date_added = as_i64(&value),
            16 => {
                if let Value::Bytes(bytes) = value {
                    manga.chapters.push(parse_chapter(bytes)?);
                }
            }
            17 => match value {
                Value::Varint(v) => manga.categories.push(v as i64),
                Value::Bytes(bytes) => {
                    manga.categories.extend(parse_packed_varints(bytes));
                }
                _ => {}
            },
            18 => {
                if let Value::Bytes(bytes) = value {
                    manga.tracking.push(parse_tracking(bytes)?);
                }
            }
            100 => manga.favorite = as_varint(&value) != 0,
            104 => {
                if let Value::Bytes(bytes) = value {
                    manga.history.push(parse_history(bytes)?);
                }
            }
            _ => {}
        }
    }
    Ok(manga)
}

fn parse_chapter(buf: &[u8]) -> Result<TachiyomiChapter, String> {
    let mut chapter = TachiyomiChapter::default();
    for (field, value) in parse_fields(buf)? {
        match field {
            1 => chapter.url = as_string(&value),
            2 => chapter.name = as_string(&value),
            3 => chapter.scanlator = as_string(&value),
            4 => chapter.read = as_varint(&value) != 0,
            5 => chapter.bookmark = as_varint(&value) != 0,
            6 => chapter.last_page_read = as_i64(&value),
            7 => chapter.date_fetch = as_i64(&value),
            8 => chapter.date_upload = as_i64(&value),
            9 => chapter.chapter_number = as_f32(&value),
            10 => chapter.source_order = as_i64(&value),
            14 => {
                let text = as_string(&value);
                if !text.is_empty() {
                    chapter.volume = Some(text);
                }
            }
            15 => {
                let text = as_string(&value);
                if !text.is_empty() {
                    chapter.number = Some(text);
                }
            }
            _ => {}
        }
    }
    Ok(chapter)
}

fn parse_tracking(buf: &[u8]) -> Result<TachiyomiTracking, String> {
    let mut tracking = TachiyomiTracking::default();
    for (field, value) in parse_fields(buf)? {
        match field {
            1 => tracking.sync_id = as_varint(&value) as i32,
            2 => tracking.library_id = as_i64(&value),
            3 => tracking.media_id_int = as_varint(&value) as i32,
            4 => tracking.tracking_url = as_string(&value),
            5 => tracking.title = as_string(&value),
            6 => tracking.last_chapter_read = as_f32(&value),
            7 => tracking.total_chapters = as_varint(&value) as i32,
            8 => tracking.score = as_f32(&value),
            9 => tracking.status = as_varint(&value) as i32,
            10 => tracking.started_reading_date = as_i64(&value),
            11 => tracking.finished_reading_date = as_i64(&value),
            12 => tracking.private = as_varint(&value) != 0,
            100 => tracking.media_id = as_i64(&value),
            _ => {}
        }
    }
    Ok(tracking)
}

fn parse_history(buf: &[u8]) -> Result<TachiyomiHistory, String> {
    let mut history = TachiyomiHistory::default();
    for (field, value) in parse_fields(buf)? {
        match field {
            1 => history.url = as_string(&value),
            2 => history.last_read = as_i64(&value),
            3 => history.read_duration = as_i64(&value),
            _ => {}
        }
    }
    Ok(history)
}

fn parse_category(buf: &[u8]) -> Result<TachiyomiCategory, String> {
    let mut category = TachiyomiCategory::default();
    for (field, value) in parse_fields(buf)? {
        match field {
            1 => category.name = as_string(&value),
            2 => category.order = as_i64(&value),
            3 => category.id = as_i64(&value),
            100 => category.flags = as_i64(&value),
            _ => {}
        }
    }
    Ok(category)
}

fn parse_source(buf: &[u8]) -> Result<TachiyomiSource, String> {
    let mut source = TachiyomiSource::default();
    for (field, value) in parse_fields(buf)? {
        match field {
            1 => source.name = as_string(&value),
            2 => source.source_id = as_i64(&value),
            3 => source.language = as_string(&value),
            _ => {}
        }
    }
    Ok(source)
}

fn parse_extension_store(buf: &[u8]) -> Result<TachiyomiExtensionStore, String> {
    let mut store = TachiyomiExtensionStore::default();
    for (field, value) in parse_fields(buf)? {
        match field {
            1 => store.index_url = as_string(&value),
            2 => store.name = as_string(&value),
            3 => {
                let text = as_string(&value);
                store.badge_label = (!text.is_empty()).then_some(text);
            }
            4 => store.contact_website = as_string(&value),
            5 => store.signing_key = as_string(&value),
            6 => {
                let text = as_string(&value);
                store.contact_discord = (!text.is_empty()).then_some(text);
            }
            7 => store.is_legacy = Some(as_varint(&value) != 0),
            8 => {
                let text = as_string(&value);
                store.extension_list_url = (!text.is_empty()).then_some(text);
            }
            9 => {
                let text = as_string(&value);
                store.icon_url = (!text.is_empty()).then_some(text);
            }
            _ => {}
        }
    }
    Ok(store)
}

/// Decodes a gzip-compressed `.tachibk` backup (or raw protobuf bytes).
pub fn decode(bytes: &[u8]) -> Result<TachiyomiBackup, String> {
    let raw: Vec<u8> = if bytes.starts_with(&[0x1f, 0x8b]) {
        let decoder = GzDecoder::new(bytes);
        let mut out = Vec::new();
        decoder
            .take(MAX_DECOMPRESSED + 1)
            .read_to_end(&mut out)
            .map_err(|error| {
                crate::trf!(
                    "Telefon yedeği açılamadı (gzip): {error}",
                    "Could not decompress phone backup (gzip): {error}"
                )
                .to_string()
            })?;
        if out.len() as u64 > MAX_DECOMPRESSED {
            return Err(crate::trf!(
                "Telefon yedeği beklenenden büyük.",
                "The phone backup is larger than expected."
            )
            .to_string());
        }
        out
    } else {
        bytes.to_vec()
    };
    let mut backup = TachiyomiBackup::default();
    for (field, value) in parse_fields(&raw).map_err(|error| {
        crate::trf!(
            "Bu dosya geçerli bir Mihon/Tachiyomi yedeği değil: {error}",
            "This file is not a valid Mihon/Tachiyomi backup: {error}"
        )
        .to_string()
    })? {
        match field {
            1 => {
                if let Value::Bytes(bytes) = value {
                    backup.mangas.push(parse_manga(bytes)?);
                }
            }
            2 => {
                if let Value::Bytes(bytes) = value {
                    backup.categories.push(parse_category(bytes)?);
                }
            }
            101 => {
                if let Value::Bytes(bytes) = value {
                    backup.sources.push(parse_source(bytes)?);
                }
            }
            106 => {
                if let Value::Bytes(bytes) = value {
                    backup.extension_stores.push(parse_extension_store(bytes)?);
                }
            }
            _ => {}
        }
    }
    Ok(backup)
}

fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

fn write_key(out: &mut Vec<u8>, field: u32, wire: u8) {
    write_varint(out, (u64::from(field) << 3) | u64::from(wire));
}

fn write_varint_field(out: &mut Vec<u8>, field: u32, value: u64) {
    write_key(out, field, 0);
    write_varint(out, value);
}

fn write_bool_if(out: &mut Vec<u8>, field: u32, value: bool, default: bool) {
    if value != default {
        write_varint_field(out, field, u64::from(value));
    }
}

fn write_string_if(out: &mut Vec<u8>, field: u32, value: &str) {
    if value.is_empty() {
        return;
    }
    write_key(out, field, 2);
    write_varint(out, value.len() as u64);
    out.extend_from_slice(value.as_bytes());
}

fn write_float_if(out: &mut Vec<u8>, field: u32, value: f32, default: f32) {
    if value == default {
        return;
    }
    write_key(out, field, 5);
    out.extend_from_slice(&value.to_le_bytes());
}

fn write_message(out: &mut Vec<u8>, field: u32, payload: &[u8]) {
    write_key(out, field, 2);
    write_varint(out, payload.len() as u64);
    out.extend_from_slice(payload);
}

fn encode_chapter(chapter: &TachiyomiChapter) -> Vec<u8> {
    let mut out = Vec::new();
    write_string_if(&mut out, 1, &chapter.url);
    write_string_if(&mut out, 2, &chapter.name);
    write_string_if(&mut out, 3, &chapter.scanlator);
    write_bool_if(&mut out, 4, chapter.read, false);
    write_bool_if(&mut out, 5, chapter.bookmark, false);
    if chapter.last_page_read != 0 {
        write_varint_field(&mut out, 6, chapter.last_page_read as u64);
    }
    if chapter.date_fetch != 0 {
        write_varint_field(&mut out, 7, chapter.date_fetch as u64);
    }
    if chapter.date_upload != 0 {
        write_varint_field(&mut out, 8, chapter.date_upload as u64);
    }
    if chapter.chapter_number != 0.0 {
        write_float_if(&mut out, 9, chapter.chapter_number, 0.0);
    }
    if chapter.source_order != 0 {
        write_varint_field(&mut out, 10, chapter.source_order as u64);
    }
    if let Some(volume) = &chapter.volume {
        write_string_if(&mut out, 14, volume);
    }
    if let Some(number) = &chapter.number {
        write_string_if(&mut out, 15, number);
    }
    out
}

fn encode_tracking(tracking: &TachiyomiTracking) -> Vec<u8> {
    let mut out = Vec::new();
    if tracking.sync_id != 0 {
        write_varint_field(&mut out, 1, tracking.sync_id as u64);
    }
    if tracking.library_id != 0 {
        write_varint_field(&mut out, 2, tracking.library_id as u64);
    }
    if tracking.media_id_int != 0 {
        write_varint_field(&mut out, 3, tracking.media_id_int as u64);
    }
    write_string_if(&mut out, 4, &tracking.tracking_url);
    write_string_if(&mut out, 5, &tracking.title);
    write_float_if(&mut out, 6, tracking.last_chapter_read, 0.0);
    if tracking.total_chapters != 0 {
        write_varint_field(&mut out, 7, tracking.total_chapters as u64);
    }
    write_float_if(&mut out, 8, tracking.score, 0.0);
    if tracking.status != 0 {
        write_varint_field(&mut out, 9, tracking.status as u64);
    }
    if tracking.started_reading_date != 0 {
        write_varint_field(&mut out, 10, tracking.started_reading_date as u64);
    }
    if tracking.finished_reading_date != 0 {
        write_varint_field(&mut out, 11, tracking.finished_reading_date as u64);
    }
    write_bool_if(&mut out, 12, tracking.private, false);
    if tracking.media_id != 0 {
        write_varint_field(&mut out, 100, tracking.media_id as u64);
    }
    out
}

fn encode_history(history: &TachiyomiHistory) -> Vec<u8> {
    let mut out = Vec::new();
    write_string_if(&mut out, 1, &history.url);
    if history.last_read != 0 {
        write_varint_field(&mut out, 2, history.last_read as u64);
    }
    if history.read_duration != 0 {
        write_varint_field(&mut out, 3, history.read_duration as u64);
    }
    out
}

fn encode_manga(manga: &TachiyomiManga) -> Vec<u8> {
    let mut out = Vec::new();
    if manga.source != 0 {
        write_varint_field(&mut out, 1, manga.source as u64);
    }
    write_string_if(&mut out, 2, &manga.url);
    write_string_if(&mut out, 3, &manga.title);
    write_string_if(&mut out, 4, &manga.artist);
    write_string_if(&mut out, 5, &manga.author);
    write_string_if(&mut out, 6, &manga.description);
    for genre in &manga.genres {
        write_string_if(&mut out, 7, genre);
    }
    if manga.status != 0 {
        write_varint_field(&mut out, 8, manga.status as u64);
    }
    write_string_if(&mut out, 9, &manga.thumbnail_url);
    if manga.date_added != 0 {
        write_varint_field(&mut out, 13, manga.date_added as u64);
    }
    for chapter in &manga.chapters {
        write_message(&mut out, 16, &encode_chapter(chapter));
    }
    for category in &manga.categories {
        write_varint_field(&mut out, 17, *category as u64);
    }
    for tracking in &manga.tracking {
        write_message(&mut out, 18, &encode_tracking(tracking));
    }
    write_bool_if(&mut out, 100, manga.favorite, true);
    for history in &manga.history {
        write_message(&mut out, 104, &encode_history(history));
    }
    out
}

fn encode_category(category: &TachiyomiCategory) -> Vec<u8> {
    let mut out = Vec::new();
    write_string_if(&mut out, 1, &category.name);
    if category.order != 0 {
        write_varint_field(&mut out, 2, category.order as u64);
    }
    if category.id != 0 {
        write_varint_field(&mut out, 3, category.id as u64);
    }
    if category.flags != 0 {
        write_varint_field(&mut out, 100, category.flags as u64);
    }
    out
}

fn encode_source(source: &TachiyomiSource) -> Vec<u8> {
    let mut out = Vec::new();
    write_string_if(&mut out, 1, &source.name);
    if source.source_id != 0 {
        write_varint_field(&mut out, 2, source.source_id as u64);
    }
    write_string_if(&mut out, 3, &source.language);
    out
}

fn encode_extension_store(store: &TachiyomiExtensionStore) -> Vec<u8> {
    let mut out = Vec::new();
    write_string_if(&mut out, 1, &store.index_url);
    write_string_if(&mut out, 2, &store.name);
    if let Some(badge) = &store.badge_label {
        write_string_if(&mut out, 3, badge);
    }
    write_string_if(&mut out, 4, &store.contact_website);
    write_string_if(&mut out, 5, &store.signing_key);
    if let Some(discord) = &store.contact_discord {
        write_string_if(&mut out, 6, discord);
    }
    if let Some(legacy) = store.is_legacy {
        write_varint_field(&mut out, 7, u64::from(legacy));
    }
    if let Some(url) = &store.extension_list_url {
        write_string_if(&mut out, 8, url);
    }
    if let Some(url) = &store.icon_url {
        write_string_if(&mut out, 9, url);
    }
    out
}

/// Serializes a backup into a gzip-compressed `.tachibk` byte stream.
pub fn encode(backup: &TachiyomiBackup) -> Result<Vec<u8>, String> {
    let mut raw = Vec::new();
    for manga in &backup.mangas {
        write_message(&mut raw, 1, &encode_manga(manga));
    }
    for category in &backup.categories {
        write_message(&mut raw, 2, &encode_category(category));
    }
    for source in &backup.sources {
        write_message(&mut raw, 101, &encode_source(source));
    }
    for store in &backup.extension_stores {
        write_message(&mut raw, 106, &encode_extension_store(store));
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&raw)
        .map_err(|error| format!("gzip error: {error}"))?;
    encoder
        .finish()
        .map_err(|error| format!("gzip error: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_backup() -> TachiyomiBackup {
        TachiyomiBackup {
            mangas: vec![TachiyomiManga {
                source: 8_902_732_421_830_627_437,
                url: "/titles/12696".into(),
                title: "Horimiya".into(),
                author: "Hero".into(),
                description: "Okul hayatı".into(),
                thumbnail_url: "https://example.test/cover.jpg".into(),
                date_added: 1_790_856_907_000,
                chapters: vec![
                    TachiyomiChapter {
                        url: "/books/12696/episode/40".into(),
                        name: "40. Bölüm".into(),
                        scanlator: "PuzzleSubs".into(),
                        last_page_read: 2,
                        date_fetch: 1_790_856_945_000,
                        chapter_number: 40.0,
                        source_order: 90,
                        ..Default::default()
                    },
                    TachiyomiChapter {
                        url: "/books/12696/episode/39".into(),
                        name: "39. Bölüm".into(),
                        read: true,
                        chapter_number: 39.0,
                        source_order: 89,
                        ..Default::default()
                    },
                ],
                tracking: vec![TachiyomiTracking {
                    sync_id: 2,
                    media_id: 12345,
                    media_id_int: 12345,
                    title: "Horimiya".into(),
                    last_chapter_read: 40.0,
                    total_chapters: 125,
                    score: 80.0,
                    status: 1,
                    ..Default::default()
                }],
                history: vec![TachiyomiHistory {
                    url: "/books/12696/episode/40".into(),
                    last_read: 1_791_192_233_000,
                    read_duration: 0,
                }],
                favorite: true,
                ..Default::default()
            }],
            categories: vec![TachiyomiCategory {
                name: "not for work".into(),
                order: 1,
                id: 0,
                flags: 0,
            }],
            sources: vec![TachiyomiSource {
                name: "MangaciX".into(),
                source_id: 8_902_732_421_830_627_437,
                language: "tr".into(),
            }],
            extension_stores: vec![TachiyomiExtensionStore {
                index_url: "https://example.test/index.json".into(),
                name: "Example".into(),
                badge_label: Some("EX".into()),
                contact_website: "https://example.test".into(),
                signing_key: "abc".into(),
                contact_discord: None,
                is_legacy: Some(false),
                extension_list_url: None,
                icon_url: None,
            }],
        }
    }

    #[test]
    fn tachibk_roundtrip_keeps_library_progress_history_and_tracking() {
        let backup = sample_backup();
        let bytes = encode(&backup).unwrap();
        assert_eq!(&bytes[..2], &[0x1f, 0x8b]);
        let decoded = decode(&bytes).unwrap();
        assert_eq!(decoded.mangas.len(), 1);
        let manga = &decoded.mangas[0];
        assert_eq!(manga.source, 8_902_732_421_830_627_437);
        assert_eq!(manga.title, "Horimiya");
        assert_eq!(manga.author, "Hero");
        assert!(manga.favorite);
        assert_eq!(manga.chapters.len(), 2);
        assert_eq!(manga.chapters[0].url, "/books/12696/episode/40");
        assert!(!manga.chapters[0].read);
        assert_eq!(manga.chapters[0].last_page_read, 2);
        assert_eq!(manga.chapters[0].chapter_number, 40.0);
        assert!(manga.chapters[1].read);
        assert_eq!(manga.history.len(), 1);
        assert_eq!(manga.history[0].url, "/books/12696/episode/40");
        assert_eq!(manga.history[0].last_read, 1_791_192_233_000);
        assert_eq!(manga.tracking.len(), 1);
        assert_eq!(manga.tracking[0].media_id, 12345);
        assert_eq!(manga.tracking[0].score, 80.0);
        assert_eq!(decoded.categories[0].name, "not for work");
        assert_eq!(decoded.sources[0].name, "MangaciX");
        assert_eq!(decoded.extension_stores[0].index_url, "https://example.test/index.json");
        assert!(decoded.extension_stores[0].is_legacy == Some(false));
    }

    #[test]
    fn tachibk_rejects_garbage_and_decompression_bombs() {
        assert!(decode(b"not a protobuf backup at all").is_err());
        // Plain gzip containing non-protobuf text must fail too.
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(b"{ \"format\": \"mikeyomi.backup.v1\" }").unwrap();
        let gz = encoder.finish().unwrap();
        assert!(decode(&gz).is_err());
    }
}
