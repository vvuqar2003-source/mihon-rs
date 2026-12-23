// MangaDex example extension for mikeyomi (native Rhai script, runs on the PC).
// Uses the public MangaDex API (https://api.mangadex.org/docs/).

const API = "https://api.mangadex.org";
const RATINGS = "&contentRating[]=safe&contentRating[]=suggestive&contentRating[]=erotica";

fn pick_title(title_map) {
    if "en" in title_map {
        return title_map["en"];
    }
    for key in title_map.keys() {
        return title_map[key];
    }
    ""
}

fn id_from_url(url) {
    regex("([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})", url)
}

fn search(query) {
    let url = API + "/manga?title=" + url_encode(query) + "&limit=10&includes[]=cover_art" + RATINGS;
    let data = json_parse(http_get(url));
    let results = [];
    for item in data.data {
        let cover = "";
        for rel in item.relationships {
            if rel.type == "cover_art" && type_of(rel.attributes) == "map" {
                cover = "https://uploads.mangadex.org/covers/" + item.id + "/" + rel.attributes.fileName + ".512.jpg";
            }
        }
        results.push(#{
            title: pick_title(item.attributes.title),
            url: API + "/manga/" + item.id,
            author: "",
            thumbnail: cover
        });
    }
    results
}

fn chapters(manga_url) {
    let id = id_from_url(manga_url);
    let list = [];
    let offset = 0;
    loop {
        let url = API + "/manga/" + id + "/feed?translatedLanguage[]=en&order[chapter]=asc&limit=100&offset="
            + offset.to_string() + RATINGS;
        let data = json_parse(http_get(url));
        for item in data.data {
            let attrs = item.attributes;
            let number = if type_of(attrs.chapter) == "string" { attrs.chapter } else { "" };
            let title = if type_of(attrs.title) == "string" { attrs.title } else { "" };
            let volume = if type_of(attrs.volume) == "string" { attrs.volume } else { "" };
            let name = "";
            if number != "" {
                name = "Ch. " + number;
                if title != "" {
                    name = name + " - " + title;
                }
            } else if title != "" {
                name = title;
            } else {
                name = "Oneshot";
            }
            list.push(#{
                name: name,
                url: API + "/chapter/" + item.id,
                number: number,
                volume: volume
            });
        }
        offset = offset + data.data.len();
        if data.data.len() < 100 || offset >= data.total {
            break;
        }
    }
    list
}

fn pages(chapter_url) {
    let id = id_from_url(chapter_url);
    let data = json_parse(http_get(API + "/at-home/server/" + id));
    let base = data.baseUrl + "/data/" + data.chapter.hash + "/";
    let urls = [];
    for file in data.chapter.data {
        urls.push(base + file);
    }
    urls
}
