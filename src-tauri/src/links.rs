//! Finds YouTube links in whatever the customer pasted.

use serde::Serialize;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Link {
    /// `list` is set when the link was copied from inside a playlist.
    Video { id: String, list: Option<String> },
    Playlist { id: String },
    /// A channel, or one tab of it, without the query.
    Channel { url: String },
    /// A link the app cannot import.
    Other { text: String },
}

/// Every link in `text`, in order and without repeats. Words that are not
/// links are skipped, so a whole chat message can be pasted.
pub fn parse(text: &str) -> Vec<Link> {
    let mut found = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '<' | '>' | '"' | '\'' | '(' | ')' | '[' | ']' | '|')) {
        if let Some(link) = parse_one(word)
            && !found.contains(&link)
        {
            found.push(link);
        }
    }
    found
}

fn parse_one(word: &str) -> Option<Link> {
    let word = word.trim_end_matches(['.', '!']);
    let lower = word.to_ascii_lowercase();
    let url = if lower.starts_with("http://") || lower.starts_with("https://") {
        Url::parse(word).ok()?
    } else if lower.contains("youtube.com/") || lower.starts_with("youtu.be/") {
        Url::parse(&format!("https://{word}")).ok()?
    } else {
        return None;
    };
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    let is = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    let other = || Some(Link::Other { text: word.to_string() });

    let path: Vec<&str> = url.path_segments().map(|s| s.filter(|p| !p.is_empty()).collect()).unwrap_or_default();
    let query = |name: &str| url.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.into_owned());
    let list = || query("list").filter(|l| importable_list(l));
    let video = |id: &str| if is_video_id(id) { Some(Link::Video { id: id.to_string(), list: list() }) } else { other() };

    if is("youtu.be") {
        return video(path.first().copied().unwrap_or_default());
    }
    if !is("youtube.com") && !is("youtube-nocookie.com") {
        return other();
    }
    match path.as_slice() {
        ["watch"] => match query("v") {
            Some(id) => video(&id),
            None => other(),
        },
        ["playlist"] => match list() {
            Some(id) => Some(Link::Playlist { id }),
            None => other(),
        },
        // studio.youtube.com/video/<id>/edit is what channel owners often copy.
        ["shorts" | "live" | "embed" | "v" | "video", id, ..] => video(id),
        [name, rest @ ..] if name.starts_with('@') && name.len() > 1 => channel(&[name], rest),
        [kind @ ("channel" | "c" | "user"), name, rest @ ..] => channel(&[kind, name], rest),
        _ => other(),
    }
}

fn channel(base: &[&str], rest: &[&str]) -> Option<Link> {
    let mut url = format!("https://www.youtube.com/{}", base.join("/"));
    if let Some(tab @ (&"videos" | &"streams" | &"shorts")) = rest.first() {
        url = format!("{url}/{tab}");
    }
    Some(Link::Channel { url })
}

fn is_video_id(id: &str) -> bool {
    id.len() == 11 && is_token(id)
}

fn is_token(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Mixes (RD...) are endless and personal, Watch Later and Liked need a login.
fn importable_list(id: &str) -> bool {
    is_token(id) && !id.starts_with("RD") && !matches!(id, "WL" | "LL" | "LM")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(id: &str) -> Link {
        Link::Video { id: id.into(), list: None }
    }

    #[test]
    fn every_way_to_link_a_video() {
        for link in [
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            "http://youtube.com/watch?app=desktop&v=aqz-KE-bpKQ&t=10s",
            "youtube.com/watch?v=aqz-KE-bpKQ",
            "m.youtube.com/watch?v=aqz-KE-bpKQ",
            "https://youtu.be/aqz-KE-bpKQ?si=abc",
            "youtu.be/aqz-KE-bpKQ",
            "https://www.youtube.com/shorts/aqz-KE-bpKQ",
            "https://www.youtube.com/live/aqz-KE-bpKQ?feature=share",
            "https://www.youtube.com/embed/aqz-KE-bpKQ",
            "https://studio.youtube.com/video/aqz-KE-bpKQ/edit",
            "https://music.youtube.com/watch?v=aqz-KE-bpKQ",
            "HTTPS://WWW.YOUTUBE.COM/watch?v=aqz-KE-bpKQ",
        ] {
            assert_eq!(parse(link), vec![video("aqz-KE-bpKQ")], "{link}");
        }
    }

    #[test]
    fn playlists() {
        let list = "PL6B3937A5D230E335";
        assert_eq!(parse(&format!("https://www.youtube.com/playlist?list={list}")), vec![Link::Playlist { id: list.into() }]);
        assert_eq!(
            parse(&format!("https://www.youtube.com/watch?v=l5OZu-IrXpw&list={list}&index=1")),
            vec![Link::Video { id: "l5OZu-IrXpw".into(), list: Some(list.into()) }]
        );
        assert_eq!(parse("https://www.youtube.com/watch?v=l5OZu-IrXpw&list=RDl5OZu-IrXpw"), vec![video("l5OZu-IrXpw")]);
        assert_eq!(parse("https://www.youtube.com/watch?v=l5OZu-IrXpw&list=WL"), vec![video("l5OZu-IrXpw")]);
        assert!(matches!(parse("https://www.youtube.com/playlist?list=WL")[..], [Link::Other { .. }]));
    }

    #[test]
    fn channels() {
        let url = |u: &str| vec![Link::Channel { url: format!("https://www.youtube.com/{u}") }];
        assert_eq!(parse("https://www.youtube.com/@BlenderOfficial"), url("@BlenderOfficial"));
        assert_eq!(parse("youtube.com/@BlenderOfficial/streams?view=0"), url("@BlenderOfficial/streams"));
        assert_eq!(parse("https://www.youtube.com/@BlenderOfficial/about"), url("@BlenderOfficial"));
        assert_eq!(parse("https://www.youtube.com/channel/UCSMOQeBJ2RAnuFungnQOxLg"), url("channel/UCSMOQeBJ2RAnuFungnQOxLg"));
    }

    #[test]
    fn messy_text() {
        let text = "hey import these: https://youtu.be/aqz-KE-bpKQ, and\r\n(youtu.be/l5OZu-IrXpw).\nhttps://youtu.be/aqz-KE-bpKQ thanks!";
        assert_eq!(parse(text), vec![video("aqz-KE-bpKQ"), video("l5OZu-IrXpw")]);
        assert_eq!(parse("no links here, version 1.2 and foo.mp4"), vec![]);
        assert_eq!(parse(""), vec![]);
    }

    #[test]
    fn links_it_cannot_import() {
        for link in [
            "https://www.twitch.tv/videos/123",
            "https://notyoutube.com/watch?v=aqz-KE-bpKQ",
            "https://youtube.com.evil.example/watch?v=aqz-KE-bpKQ",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/watch?v=--exec=calc",
            "https://www.youtube.com/",
            "https://youtu.be/",
        ] {
            assert!(matches!(parse(link)[..], [Link::Other { .. }]), "{link}");
        }
    }
}
