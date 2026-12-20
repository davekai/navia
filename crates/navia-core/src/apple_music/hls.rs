//! the HLS playlists behind Apple Music's motion art: the master's variants, the one to play at a size, and a
//! variant's pieces so it can be kept as one file.

use std::collections::HashMap;

use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoCodec {
    Hevc,
    H264,
}

impl VideoCodec {
    pub fn id(self) -> &'static str {
        match self {
            VideoCodec::Hevc => "hevc",
            VideoCodec::H264 => "h264",
        }
    }
}

/// one stream of a master playlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variant {
    /// the variant's own media playlist, absolute.
    pub url: String,
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    /// bits per second, the average when the playlist gives one.
    pub bitrate: u64,
    pub sdr: bool,
}

/// `KEY=VALUE` pairs of a tag, with quoted values kept whole.
fn attributes(list: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut rest = list.trim();
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim();
        let after = &rest[eq + 1..];
        let (value, next) = match after.strip_prefix('"') {
            Some(quoted) => match quoted.find('"') {
                Some(end) => (&quoted[..end], &quoted[end + 1..]),
                None => (quoted, ""),
            },
            None => match after.find(',') {
                Some(end) => (&after[..end], &after[end..]),
                None => (after, ""),
            },
        };
        out.push((name, value.trim()));
        rest = next.trim_start_matches(',').trim_start();
    }
    out
}

fn attribute<'a>(attrs: &[(&str, &'a str)], name: &str) -> Option<&'a str> {
    attrs.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| *v)
}

/// the video codec of a `CODECS` list. other video codecs (Dolby Vision, AV1, VP9) give `None`, audio ones are passed over.
fn video_codec(codecs: &str) -> Option<VideoCodec> {
    for codec in codecs.split(',').map(|c| c.trim().to_ascii_lowercase()) {
        let family = codec.split('.').next().unwrap_or_default();
        match family {
            "hvc1" | "hev1" => return Some(VideoCodec::Hevc),
            "avc1" | "avc3" => return Some(VideoCodec::H264),
            "dvh1" | "dvhe" | "dva1" | "dvav" | "av01" | "vp09" | "vp08" => return None,
            _ => {}
        }
    }
    None
}

fn resolution(text: &str) -> Option<(u32, u32)> {
    let (w, h) = text.split_once(['x', 'X'])?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?)).filter(|(w, h)| *w > 0 && *h > 0)
}

fn resolve(base: Option<&Url>, reference: &str) -> Option<String> {
    match base {
        Some(base) => base.join(reference).ok().map(String::from),
        None => Url::parse(reference).ok().map(String::from),
    }
}

/// the playable variants of a master playlist, in its order.
pub fn variants(master: &str, master_url: &str) -> Vec<Variant> {
    let base = Url::parse(master_url).ok();
    let mut out = Vec::new();
    let mut pending: Option<Vec<(&str, &str)>> = None;
    for line in master.lines().map(str::trim) {
        if let Some(list) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            pending = Some(attributes(list));
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(attrs) = pending.take() else { continue };
        let Some(codec) = attribute(&attrs, "CODECS").and_then(video_codec) else { continue };
        let Some((width, height)) = attribute(&attrs, "RESOLUTION").and_then(resolution) else { continue };
        let bitrate = attribute(&attrs, "AVERAGE-BANDWIDTH").or_else(|| attribute(&attrs, "BANDWIDTH")).and_then(|b| b.parse().ok()).unwrap_or(0);
        let sdr = attribute(&attrs, "VIDEO-RANGE").is_none_or(|r| r.eq_ignore_ascii_case("SDR"));
        let Some(url) = resolve(base.as_ref(), line) else { continue };
        out.push(Variant { url, codec, width, height, bitrate, sdr });
    }
    out
}

/// the variant to play in a box of `width` x `height` pixels (on-screen size times the display scale): HEVC when the
/// platform decodes it in hardware, else H.264, SDR when there is one. the smallest that fills the box without
/// upscaling, the best bitrate at that size. when none is that big, the largest.
pub fn pick(variants: &[Variant], width: u32, height: u32, hevc_in_hardware: bool) -> Option<&Variant> {
    let family = |codec: VideoCodec| {
        let all: Vec<&Variant> = variants.iter().filter(|v| v.codec == codec).collect();
        if all.iter().any(|v| v.sdr) { all.into_iter().filter(|v| v.sdr).collect() } else { all }
    };
    let order = if hevc_in_hardware { [VideoCodec::Hevc, VideoCodec::H264] } else { [VideoCodec::H264, VideoCodec::Hevc] };
    let set: Vec<&Variant> = order.into_iter().map(family).find(|s| !s.is_empty())?;
    let area = |v: &Variant| u64::from(v.width) * u64::from(v.height);
    let covering = set.iter().filter(|v| v.width >= width && v.height >= height).min_by(|a, b| area(a).cmp(&area(b)).then(b.bitrate.cmp(&a.bitrate)));
    match covering {
        Some(v) => Some(*v),
        None => set.into_iter().max_by(|a, b| area(a).cmp(&area(b)).then(a.bitrate.cmp(&b.bitrate))),
    }
}

/// a part of a media playlist's file: the whole resource, or `length` bytes from `offset`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Piece {
    pub url: String,
    pub range: Option<(u64, u64)>,
}

/// `length[@offset]`.
fn byte_range(text: &str) -> Option<(u64, Option<u64>)> {
    let (length, offset) = match text.split_once('@') {
        Some((l, o)) => (l, Some(o.trim().parse().ok()?)),
        None => (text, None),
    };
    Some((length.trim().parse().ok()?, offset))
}

/// a piece at its place in its file: a range without an offset starts where the file's last one ended.
fn placed(url: String, range: Option<(u64, Option<u64>)>, ends: &mut HashMap<String, u64>) -> Piece {
    let range = range.map(|(length, offset)| {
        let offset = offset.unwrap_or_else(|| ends.get(&url).copied().unwrap_or(0));
        ends.insert(url.clone(), offset + length);
        (offset, length)
    });
    Piece { url, range }
}

/// a variant's init section then its segments, in play order, as absolute pieces. refused: encrypted, unfinished (live),
/// or with more than one init section, since those don't join into one playable file.
pub(crate) fn media_pieces(playlist: &str, playlist_url: &str) -> Result<Vec<Piece>, String> {
    let base = Url::parse(playlist_url).map_err(|e| e.to_string())?;
    let mut init: Option<Piece> = None;
    let mut segments = Vec::new();
    let mut ends: HashMap<String, u64> = HashMap::new();
    let mut next_range: Option<(u64, Option<u64>)> = None;
    let mut finished = false;
    for line in playlist.lines().map(str::trim) {
        if let Some(list) = line.strip_prefix("#EXT-X-KEY:") {
            if attribute(&attributes(list), "METHOD").is_some_and(|m| !m.eq_ignore_ascii_case("NONE")) {
                return Err("encrypted".into());
            }
        } else if let Some(list) = line.strip_prefix("#EXT-X-MAP:") {
            if init.is_some() {
                return Err("more than one init section".into());
            }
            let attrs = attributes(list);
            let uri = attribute(&attrs, "URI").ok_or("an init section without a URI")?;
            let url = resolve(Some(&base), uri).ok_or("an init section with a bad URI")?;
            let range = match attribute(&attrs, "BYTERANGE") {
                Some(r) => Some(byte_range(r).ok_or("a bad init byte range")?),
                None => None,
            };
            init = Some(placed(url, range, &mut ends));
        } else if let Some(range) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            next_range = Some(byte_range(range).ok_or("a bad byte range")?);
        } else if line == "#EXT-X-ENDLIST" {
            finished = true;
        } else if !line.is_empty() && !line.starts_with('#') {
            let url = resolve(Some(&base), line).ok_or("a segment with a bad URI")?;
            let range = next_range.take();
            segments.push(placed(url, range, &mut ends));
        }
    }
    if !finished {
        return Err("not a finished playlist".into());
    }
    if segments.is_empty() {
        return Err("no segments".into());
    }
    Ok(init.into_iter().chain(segments).collect())
}

/// the pieces with each run of back-to-back ranges of one file joined, so a variant kept in one file is one request.
pub(crate) fn joined(pieces: &[Piece]) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for piece in pieces {
        if let Some(last) = out.last_mut()
            && last.url == piece.url
            && let (Some((offset, length)), Some((next, more))) = (last.range, piece.range)
            && offset + length == next
        {
            last.range = Some((offset, length + more));
            continue;
        }
        out.push(piece.clone());
    }
    out
}

/// the bytes the pieces add up to, when every one gives its length.
pub(crate) fn known_size(pieces: &[Piece]) -> Option<u64> {
    pieces.iter().map(|p| p.range.map(|(_, length)| length)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://video.example/hls/P1_default.m3u8";

    fn master() -> String {
        let row = |codec: &str, res: &str, bw: u64, range: &str, name: &str| {
            format!("#EXT-X-STREAM-INF:AVERAGE-BANDWIDTH={bw},BANDWIDTH={},VIDEO-RANGE={range},CODECS=\"{codec}\",FRAME-RATE=25.000,RESOLUTION={res}\n{name}.m3u8\n", bw + 1000)
        };
        let mut text = String::from("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-INDEPENDENT-SEGMENTS\n\n");
        for (codec, res, bw, name) in [
            ("avc1.64001f", "1024x576", 2_065_526, "a1024"),
            ("hvc1.2.20000000.L123.B0", "1024x576", 1_481_788, "h1024"),
            ("avc1.64001f", "480x270", 261_360, "a480"),
            ("avc1.64001f,mp4a.40.2", "1280x720", 2_786_504, "a1280lo"),
            ("avc1.64001f", "1280x720", 3_779_335, "a1280hi"),
            ("avc1.640028", "1920x1080", 9_671_855, "a1920"),
            ("hvc1.2.20000000.L123.B0", "480x270", 265_497, "h480"),
            ("hvc1.2.20000000.L123.B0", "1280x720", 2_031_109, "h1280"),
            ("hvc1.2.20000000.H150.B0", "3840x2160", 20_534_740, "h3840"),
            ("dvh1.05.06", "3840x2160", 30_000_000, "dv3840"),
        ] {
            text.push_str(&row(codec, res, bw, "SDR", name));
        }
        text.push_str(&row("hvc1.2.20000000.H150.B0", "2560x1440", 12_000_000, "PQ", "h2560pq"));
        text
    }

    fn name(v: Option<&Variant>) -> &str {
        let url = v.map(|v| v.url.as_str()).unwrap_or_default();
        url.rsplit('/').next().unwrap_or_default().trim_end_matches(".m3u8")
    }

    #[test]
    fn a_master_reads_into_playable_variants() {
        let all = variants(&master(), BASE);
        assert_eq!(all.len(), 10, "Dolby Vision is left out");
        assert_eq!(all[0], Variant { url: "https://video.example/hls/a1024.m3u8".into(), codec: VideoCodec::H264, width: 1024, height: 576, bitrate: 2_065_526, sdr: true });
        assert_eq!(all[3].codec, VideoCodec::H264, "an audio codec in the list is passed over");
        assert!(!all[9].sdr);
    }

    #[test]
    fn hevc_plays_when_the_platform_decodes_it_in_hardware_and_h264_when_not() {
        let all = variants(&master(), BASE);
        assert_eq!(name(pick(&all, 1000, 560, true)), "h1024");
        assert_eq!(name(pick(&all, 1000, 560, false)), "a1024");
    }

    #[test]
    fn the_smallest_variant_that_fills_the_box_never_a_bigger_one() {
        let all = variants(&master(), BASE);
        assert_eq!(name(pick(&all, 1024, 576, false)), "a1024", "an exact fit");
        assert_eq!(name(pick(&all, 1025, 300, false)), "a1280hi", "one pixel wider needs the next size, at its best bitrate");
        assert_eq!(name(pick(&all, 400, 500, false)), "a1024", "a tall box filled by a wide video needs the height");
        assert_eq!(name(pick(&all, 200, 100, true)), "h480");
        assert_eq!(name(pick(&all, 0, 0, false)), "a480");
    }

    #[test]
    fn a_box_bigger_than_every_variant_gets_the_largest() {
        let all = variants(&master(), BASE);
        assert_eq!(name(pick(&all, 5120, 2880, false)), "a1920");
        assert_eq!(name(pick(&all, 5120, 2880, true)), "h3840", "SDR before a larger HDR one");
    }

    #[test]
    fn one_codec_alone_still_plays() {
        let only_hevc: Vec<Variant> = variants(&master(), BASE).into_iter().filter(|v| v.codec == VideoCodec::Hevc).collect();
        assert_eq!(name(pick(&only_hevc, 1000, 500, false)), "h1024", "software decoding beats no video");
        assert_eq!(pick(&[], 100, 100, true), None);
    }

    #[test]
    fn quoted_attributes_keep_their_commas() {
        let attrs = attributes(r#"BANDWIDTH=10,CODECS="avc1.64001f,mp4a.40.2",RESOLUTION=640x360"#);
        assert_eq!(attrs, vec![("BANDWIDTH", "10"), ("CODECS", "avc1.64001f,mp4a.40.2"), ("RESOLUTION", "640x360")]);
    }

    const MEDIA: &str = "#EXTM3U\n#EXT-X-TARGETDURATION:3\n#EXT-X-VERSION:7\n#EXT-X-PLAYLIST-TYPE:VOD\n\
        #EXT-X-MAP:URI=\"v-.mp4\",BYTERANGE=\"878@0\"\n#EXTINF:3.28000,\t\n#EXT-X-BYTERANGE:124135@878\nv-.mp4\n\
        #EXTINF:3.28000,\t\n#EXT-X-BYTERANGE:99846\nv-.mp4\n#EXTINF:3.28000,\t\n#EXT-X-BYTERANGE:96613@224859\nv-.mp4\n#EXT-X-ENDLIST\n";

    #[test]
    fn a_variant_in_one_file_is_one_request_for_the_whole_run() {
        let url = "https://video.example/hls/v.m3u8";
        let pieces = media_pieces(MEDIA, url).unwrap();
        let file = "https://video.example/hls/v-.mp4".to_string();
        assert_eq!(pieces, vec![
            Piece { url: file.clone(), range: Some((0, 878)) },
            Piece { url: file.clone(), range: Some((878, 124135)) },
            Piece { url: file.clone(), range: Some((125013, 99846)) },
            Piece { url: file.clone(), range: Some((224859, 96613)) },
        ], "a range without an offset follows the one before");
        assert_eq!(joined(&pieces), vec![Piece { url: file, range: Some((0, 321472)) }]);
        assert_eq!(known_size(&pieces), Some(321472));
    }

    #[test]
    fn separate_segment_files_stay_separate() {
        let text = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:2,\nseg1.m4s\n#EXTINF:2,\nseg2.m4s\n#EXT-X-ENDLIST\n";
        let pieces = media_pieces(text, "https://video.example/hls/v.m3u8").unwrap();
        assert_eq!(joined(&pieces).len(), 3);
        assert_eq!(known_size(&pieces), None);
    }

    #[test]
    fn playlists_that_cannot_become_one_file_are_refused() {
        let url = "https://video.example/hls/v.m3u8";
        assert!(media_pieces("#EXTM3U\n#EXTINF:2,\nseg1.ts\n", url).is_err(), "live");
        assert!(media_pieces("#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:2,\nseg1.ts\n#EXT-X-ENDLIST\n", url).is_err());
        assert!(media_pieces("#EXTM3U\n#EXT-X-MAP:URI=\"a.mp4\"\n#EXTINF:2,\ns1.m4s\n#EXT-X-MAP:URI=\"b.mp4\"\n#EXTINF:2,\ns2.m4s\n#EXT-X-ENDLIST\n", url).is_err());
        assert!(media_pieces("#EXTM3U\n#EXT-X-KEY:METHOD=NONE\n#EXTINF:2,\nseg1.ts\n#EXT-X-ENDLIST\n", url).is_ok());
    }
}
