//! what a song title says about its recording, for matching another service's song to the library.
//!
//! a title is its core plus decorations at the end: "(feat. X)", "[Live]", " - 2011 Remaster".
//! each decoration is a credit or an edition note (dropped), a tag that makes another recording
//! (live, remix, sped up…), a label that only changes the length (radio edit, clean, extended),
//! or part of the title ("(Part 2)"), which ends the stripping.

use std::collections::BTreeSet;

use crate::lanyard::matching::{bare_title, credit_names, key};

/// what makes another recording: both sides must carry the same tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tag {
    Live,
    Acoustic,
    Instrumental,
    Remix,
    SpedUp,
    Slowed,
    Karaoke,
    Cover,
    Demo,
    /// an outtake or a numbered or early take, not the released one.
    Take,
    Unplugged,
    Acapella,
}

/// a label that keeps the recording but changes its length.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cut {
    #[default]
    Plain,
    /// radio edit, single version, short version: a shorter cut, so lengths may differ a lot.
    Edit,
    /// clean, explicit, censored: a few seconds at most.
    Rating,
    /// extended, 12" or long version: only the length can tell whether the other side is the same.
    Extended,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Version {
    /// the title without decorations, as [`key`].
    pub core: String,
    /// the title up to its first bracket or dash, as [`key`]: for the loose comparisons.
    pub bare: String,
    pub tags: BTreeSet<Tag>,
    /// remixers named, as [`key`].
    pub remixers: Vec<String>,
    pub cut: Cut,
    /// guests credited in the title ("feat. X"), as [`key`].
    pub guests: Vec<String>,
}

const CREDITS: &[&str] = &["feat", "ft", "featuring", "with", "prod", "produced by"];
const EDITION: &[&str] = &[
    "remaster", "remastered", "remasterizado", "remasterizada", "remasterise", "remasterisee", "remasterizzato", "master", "mastered", "digital", "digitally",
    "version", "versions", "deluxe", "edition", "expanded", "anniversary", "bonus", "track", "original", "album", "mono", "stereo", "mix", "the", "a", "of",
    "from", "soundtrack", "ost", "motion", "picture", "series", "re", "recorded", "rerecorded", "hd", "hq", "single", "lp", "ep", "special", "collectors",
    "legacy", "reissue", "edit", "in", "and", "remix", "remixed",
];
/// a note on an album with one of these names an edition, whatever else it says ("Super Deluxe", "International Edition").
const ALBUM_EDITION: &[&str] = &["deluxe", "edition", "expanded", "anniversary", "remaster", "remastered", "reissue"];
/// words two spellings of one edition differ by.
const EDITION_FILLER: &[&str] = &["edition", "version", "the", "explicit", "clean", "remaster", "remastered"];
const RATING_WORDS: &[&str] = &["clean", "explicit", "censored", "dirty", "uncensored"];
const EXTENDED_WORDS: &[&str] = &["extended", "12", "12inch", "long", "full", "club", "maxi"];
const REMIX_WORDS: &[&str] = &["remix", "remixed", "rework", "rmx", "bootleg", "vip", "flip", "dub", "mashup"];
/// words of a mix note that don't name a remixer.
const PLAIN_MIX_WORDS: &[&str] = &["original", "extended", "radio", "club", "album", "single", "mix", "edit", "version", "the", "12", "7", "inch", "long", "short", "remastered", "remaster", "mono", "stereo"];

fn is_year(w: &str) -> bool {
    w.len() == 4 && w.bytes().all(|b| b.is_ascii_digit())
}

fn is_ordinal(w: &str) -> bool {
    w.is_ascii() && w.len() > 2 && w[..w.len() - 2].bytes().all(|b| b.is_ascii_digit()) && ["st", "nd", "rd", "th"].contains(&&w[w.len() - 2..])
}

fn has_phrase(words: &[&str], phrase: &[&str]) -> bool {
    words.windows(phrase.len()).any(|w| w == phrase)
}

/// the names in a credit decoration ("feat. A & B", "with A and B").
fn guests(inner: &str) -> Vec<String> {
    let lower = inner.trim().to_lowercase();
    let Some(rest) = ["feat. ", "feat ", "ft. ", "ft ", "featuring ", "with "].iter().find_map(|p| lower.strip_prefix(p)) else { return Vec::new() };
    // after "feat." an "and" joins guests too.
    credit_names(rest).into_iter().flat_map(|n| n.split(" and ")).map(key).filter(|p| !p.is_empty()).collect()
}

/// what one decoration is.
enum Note {
    Drop,
    Mark { tags: Vec<Tag>, remixers: Vec<String>, cut: Cut },
    Keep,
}

fn note(inner: &str, album: bool) -> Note {
    let lower = inner.trim().to_lowercase();
    if CREDITS.iter().any(|c| lower.starts_with(&format!("{c} ")) || lower.starts_with(&format!("{c}. "))) {
        return Note::Drop;
    }
    // "12\"" and "7\"" lose their marks in `key`.
    let text = key(&lower.replace("12\"", " 12inch ").replace("7\"", " 7inch ").replace("12''", " 12inch ").replace("7''", " 7inch "));
    let words: Vec<&str> = text.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return Note::Drop;
    }
    let any = |list: &[&str]| words.iter().any(|w| list.contains(w));
    let mut tags = Vec::new();
    if words.contains(&"live") || has_phrase(&words, &["en", "vivo"]) || has_phrase(&words, &["en", "directo"]) || has_phrase(&words, &["in", "concert"]) {
        tags.push(Tag::Live);
    }
    for (word, tag) in [("acoustic", Tag::Acoustic), ("instrumental", Tag::Instrumental), ("karaoke", Tag::Karaoke), ("demo", Tag::Demo), ("unplugged", Tag::Unplugged), ("acapella", Tag::Acapella), ("cappella", Tag::Acapella), ("cover", Tag::Cover), ("tribute", Tag::Cover), ("nightcore", Tag::SpedUp)] {
        if words.contains(&word) {
            tags.push(tag);
        }
    }
    let take = words.iter().position(|w| *w == "take" || *w == "takes");
    if words.iter().any(|w| matches!(*w, "outtake" | "outtakes"))
        || take.is_some_and(|at| words.get(at + 1).is_some_and(|w| w.bytes().all(|b| b.is_ascii_digit())) || (at > 0 && matches!(words[at - 1], "early" | "alternate" | "alt" | "first" | "rough" | "studio")))
    {
        tags.push(Tag::Take);
    }
    if has_phrase(&words, &["sped", "up"]) || has_phrase(&words, &["speed", "up"]) || words.contains(&"spedup") {
        tags.push(Tag::SpedUp);
    }
    if words.iter().any(|w| matches!(*w, "slowed" | "reverb")) && !words.contains(&"motion") {
        tags.push(Tag::Slowed);
    }
    if has_phrase(&words, &["made", "famous"]) || has_phrase(&words, &["in", "the", "style"]) || has_phrase(&words, &["originally", "performed"]) {
        tags.push(Tag::Karaoke);
    }
    let remix = any(REMIX_WORDS);
    let named_mix = words.contains(&"mix") && words.iter().any(|w| !PLAIN_MIX_WORDS.contains(w) && !is_year(w) && !EDITION.contains(w));
    let mut remixers = Vec::new();
    if remix || named_mix {
        tags.push(Tag::Remix);
        let name: Vec<&str> = words.iter().copied().filter(|w| !REMIX_WORDS.contains(w) && !PLAIN_MIX_WORDS.contains(w) && !is_year(w)).collect();
        if !name.is_empty() {
            remixers.push(name.join(" "));
        }
    }
    let cut = if any(EXTENDED_WORDS) && (words.contains(&"extended") || any(&["mix", "version", "edit", "12inch", "remix"]) || words.contains(&"12")) {
        Cut::Extended
    } else if any(RATING_WORDS) {
        Cut::Rating
    } else if (words.contains(&"edit") || has_phrase(&words, &["radio", "version"]) || has_phrase(&words, &["single", "version"]) || has_phrase(&words, &["short", "version"]) || words.contains(&"7inch"))
        && !words.contains(&"extended")
    {
        Cut::Edit
    } else {
        Cut::Plain
    };
    if !tags.is_empty() || cut != Cut::Plain {
        return Note::Mark { tags, remixers, cut };
    }
    let edition = |w: &&str| EDITION.contains(w) || is_year(w) || is_ordinal(w);
    if lower.starts_with("from ") || words.iter().all(edition) || (album && any(ALBUM_EDITION)) {
        return Note::Drop;
    }
    Note::Keep
}

impl Version {
    pub fn parse(title: &str) -> Self {
        Self::read(title, false)
    }

    pub fn parse_album(title: &str) -> Self {
        Self::read(title, true)
    }

    fn read(title: &str, album: bool) -> Self {
        let mut out = Version::default();
        let mut t = title.trim().to_string();
        loop {
            let last = t.chars().last();
            let bracket = last.filter(|c| matches!(c, ')' | ']' | '}')).and_then(|close| {
                let open = match close {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                t.rfind(open)
            });
            let dash = [" - ", " – ", " — "].iter().filter_map(|d| t.rfind(d).map(|at| (at, d.len()))).max();
            let (at, inner) = match (bracket.filter(|at| *at > 0), dash.filter(|(at, _)| *at > 0)) {
                (Some(at), _) => (at, t[at + 1..t.len() - 1].to_string()),
                (None, Some((at, len))) => (at, t[at + len..].to_string()),
                _ => break,
            };
            out.guests.extend(guests(&inner));
            match note(&inner, album) {
                Note::Keep => break,
                Note::Drop => {}
                Note::Mark { tags, remixers, cut } => {
                    out.tags.extend(tags);
                    out.remixers.extend(remixers);
                    if cut != Cut::Plain {
                        out.cut = cut;
                    }
                }
            }
            t.truncate(at);
            t = t.trim_end().to_string();
            if t.is_empty() {
                break;
            }
        }
        let lower = t.to_lowercase();
        if let Some(at) = [" feat. ", " feat ", " ft. ", " ft ", " featuring "].iter().filter_map(|p| lower.find(p)).filter(|at| *at > 0).min()
            && t.is_char_boundary(at)
        {
            out.guests.extend(guests(t[at..].trim()));
            t.truncate(at);
        }
        out.core = key(&t);
        if out.core.is_empty() {
            out.core = key(title);
        }
        out.bare = key(bare_title(title));
        if out.bare.is_empty() {
            out.bare = out.core.clone();
        }
        out.remixers.sort();
        out.remixers.dedup();
        out
    }

    /// with what the album name says: a live, karaoke or tribute album marks its songs too.
    pub fn with_album(mut self, album: &str) -> Self {
        self.tags.extend(album_tags(album));
        self
    }

    /// the same recording as far as the titles tell: the same tags, and the same remixer when both name one.
    pub fn same_recording(&self, other: &Version) -> bool {
        self.tags == other.tags && (self.remixers.is_empty() || other.remixers.is_empty() || self.remixers == other.remixers)
    }
}

/// how far apart two names of one album are in the edition they name: 0 for "(Super Deluxe)" and "(Super Deluxe Edition)".
pub fn edition_distance(a: &str, b: &str) -> usize {
    let words = |album: &str| -> BTreeSet<String> {
        let title = Version::parse_album(album).core.split(' ').count();
        key(album).split(' ').skip(title).filter(|w| !EDITION_FILLER.contains(w) && !is_year(w)).map(str::to_string).collect()
    };
    words(a).symmetric_difference(&words(b)).count()
}

/// tags an album name gives its songs. a word "live" alone isn't enough ("Live Through This").
pub fn album_tags(album: &str) -> BTreeSet<Tag> {
    let mut tags = BTreeSet::new();
    let k = key(album);
    let words: Vec<&str> = k.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return tags;
    }
    let live_lead = words.first() == Some(&"live") && words.get(1).is_none_or(|w| matches!(*w, "at" | "in" | "from" | "on" | "aid" | "and" | "8" | "1975" | "1977" | "1985"));
    let live_tail = words.last() == Some(&"live") && words.len() > 1;
    let in_concert = has_phrase(&words, &["in", "concert"]) || has_phrase(&words, &["en", "vivo"]) || has_phrase(&words, &["live", "at"]) || has_phrase(&words, &["live", "in"]) || has_phrase(&words, &["live", "from"]);
    let bracket_live = Version::parse(album).tags.contains(&Tag::Live);
    if live_lead || live_tail || in_concert || bracket_live {
        tags.insert(Tag::Live);
    }
    if words.contains(&"unplugged") {
        tags.insert(Tag::Unplugged);
    }
    if words.contains(&"karaoke") || has_phrase(&words, &["made", "famous"]) {
        tags.insert(Tag::Karaoke);
    }
    if words.contains(&"tribute") {
        tags.insert(Tag::Cover);
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(title: &str) -> Vec<Tag> {
        Version::parse(title).tags.into_iter().collect()
    }

    #[test]
    fn credits_and_editions_come_off() {
        for t in ["Song (feat. Guest)", "Song [feat. Guest]", "Song feat. Guest", "Song ft. Guest", "Song - Remastered 2011", "Song (2011 Remaster)", "Song - 2011 Remaster", "Song (Remastered Version)", "Song [Deluxe Edition]", "Song (25th Anniversary Edition)", "Song - From \"The Movie\"", "Song (with Guest)", "Song (Bonus Track)", "Song - Mono", "Song (Original Mix)"] {
            let v = Version::parse(t);
            assert_eq!((v.core.as_str(), v.tags.is_empty(), v.cut), ("song", true, Cut::Plain), "{t}");
        }
        assert_eq!(Version::parse("Sweet Dreams (Are Made of This) - 2005 Remaster").core, "sweet dreams are made of this");
        assert_eq!(Version::parse("Sweet Dreams (Are Made of This) (2005 Remaster)").core, "sweet dreams are made of this");
        assert_eq!(Version::parse("Song (Part 2)").core, "song part 2");
        assert_eq!(Version::parse("Don’t Stop Me Now").core, Version::parse("DONT stop me now!").core);
        assert_eq!(Version::parse("Beyoncé").core, "beyonce");
        assert_eq!(Version::parse("(I Can't Get No) Satisfaction").core, "i cant get no satisfaction");
        assert_eq!(Version::parse("Song (Live) [2011 Remaster]").core, "song");
    }

    #[test]
    fn an_albums_edition_comes_off_however_its_worded() {
        for t in ["Album (Super Deluxe)", "Album (Super Deluxe Edition)", "Album (International Edition)", "Album [Limited Edition] (2011 Remaster)", "Album (deluxe, Mastered for Phones)"] {
            assert_eq!(Version::parse_album(t).core, "album", "{t}");
        }
        assert_eq!(Version::parse_album("Album (Somebody's Version) [Deluxe]").core, "album somebodys version", "a new recording, not an edition");
        assert_eq!(Version::parse_album("Album (Part 2)").core, "album part 2");
        assert_eq!(edition_distance("Album (Super Deluxe)", "Album (Super Deluxe Edition)"), 0);
        assert_eq!(edition_distance("Album (Super Deluxe)", "Album (Deluxe Edition)"), 1);
        assert_eq!(edition_distance("The Album (Super Deluxe)", "The Album"), 2);
        assert_eq!(edition_distance("Album", "Album (2011 Remaster)"), 0, "closer to the plain album than its deluxe edition");
    }

    #[test]
    fn other_recordings_carry_tags() {
        assert_eq!(tags("Song - Live at Wembley 1986"), [Tag::Live]);
        assert_eq!(tags("Song (Live)"), [Tag::Live]);
        assert_eq!(tags("Song (En Vivo)"), [Tag::Live]);
        assert_eq!(tags("Song - Acoustic"), [Tag::Acoustic]);
        assert_eq!(tags("Song (Acoustic Version)"), [Tag::Acoustic]);
        assert_eq!(tags("Song - Instrumental"), [Tag::Instrumental]);
        assert_eq!(tags("Song (Sped Up)"), [Tag::SpedUp]);
        assert_eq!(tags("Song (Slowed + Reverb)"), [Tag::Slowed]);
        assert_eq!(tags("Song (Karaoke Version)"), [Tag::Karaoke]);
        assert_eq!(tags("Song (Made Famous by Main)"), [Tag::Karaoke]);
        assert_eq!(tags("Song (Cover)"), [Tag::Cover]);
        assert_eq!(tags("Song - Demo"), [Tag::Demo]);
        assert_eq!(tags("Dreams (Take 2)"), [Tag::Take]);
        assert_eq!(tags("Go Your Own Way (Early Take)"), [Tag::Take]);
        assert_eq!(tags("Song - Outtake"), [Tag::Take]);
        assert!(tags("Song (Take Me Home)").is_empty(), "a title phrase isn't a take");
        assert_eq!(tags("Song (MTV Unplugged)"), [Tag::Unplugged]);
        let remix = Version::parse("Song - Kygo Remix");
        assert_eq!((remix.tags.into_iter().collect::<Vec<_>>(), remix.remixers), (vec![Tag::Remix], vec!["kygo".to_string()]));
        let mix = Version::parse("Song (Hot Remix / Remastered Version)");
        assert!(mix.tags.contains(&Tag::Remix), "{mix:?}");
        assert!(tags("Live Forever").is_empty(), "a title word isn't a tag");
        assert!(tags("Song (Slow Motion)").is_empty() || tags("Song (Slow Motion)") == [Tag::Slowed]);
    }

    #[test]
    fn length_labels_are_cuts() {
        assert_eq!(Version::parse("Song (Radio Edit)").cut, Cut::Edit);
        assert_eq!(Version::parse("Song - Single Version").cut, Cut::Edit);
        assert_eq!(Version::parse("Song - Edit").cut, Cut::Edit);
        assert_eq!(Version::parse("Song (7\" Version)").cut, Cut::Edit);
        assert_eq!(Version::parse("Song (Clean)").cut, Cut::Rating);
        assert_eq!(Version::parse("Song [Explicit]").cut, Cut::Rating);
        assert_eq!(Version::parse("Song - Extended Mix").cut, Cut::Extended);
        assert_eq!(Version::parse("Song (Extended Version)").cut, Cut::Extended);
        assert_eq!(Version::parse("Song (12\" Version)").cut, Cut::Extended);
        for t in ["Song (Radio Edit)", "Song - Extended Mix", "Song (Clean)"] {
            let v = Version::parse(t);
            assert!(v.tags.is_empty() && v.core == "song", "{t}: {v:?}");
        }
    }

    #[test]
    fn guests_come_from_the_title() {
        assert_eq!(Version::parse("Song (feat. Pharrell Williams and Nile Rodgers)").guests, ["pharrell williams", "nile rodgers"]);
        assert_eq!(Version::parse("Song [with A & B] - 2011 Remaster").guests, ["a", "b"]);
        assert_eq!(Version::parse("Song feat. Guest").guests, ["guest"]);
        assert!(Version::parse("Song (Part 2)").guests.is_empty());
    }

    #[test]
    fn albums_tag_their_songs() {
        assert!(album_tags("Live at Wembley").contains(&Tag::Live));
        assert!(album_tags("Alive in America (Live)").contains(&Tag::Live));
        assert!(album_tags("Unplugged in New York").contains(&Tag::Unplugged));
        assert!(album_tags("Songs Made Famous by Queen").contains(&Tag::Karaoke));
        assert!(album_tags("Live Through This").is_empty());
        assert!(album_tags("Love Live Forever").is_empty());
        assert!(album_tags("Rumours").is_empty());
    }

    #[test]
    fn remixers_must_agree_when_both_name_one() {
        let a = Version::parse("Song - Kygo Remix");
        assert!(a.same_recording(&Version::parse("Song (Kygo Remix)")));
        assert!(!a.same_recording(&Version::parse("Song (Other Remix)")));
        assert!(!a.same_recording(&Version::parse("Song")));
        assert!(Version::parse("Song (Remix)").same_recording(&a));
    }
}
