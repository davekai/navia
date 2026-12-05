//! Artist, album and genre text in song rows as links. Hovering underlines the text and a
//! click opens that page. Ctrl or Shift clicks still extend the selection. Text the library
//! can't resolve stays plain.

use gpui::prelude::*;
use crate::ui::{FullTextTip, LinkCursor};
use gpui::{AnyElement, Context, Hsla, MouseButton, SharedString, div, px};

use crate::model::Song;
use crate::pages::Route;
use crate::shell::Shell;

#[derive(Clone, Debug, PartialEq)]
pub enum LinkTarget {
    Artist(SharedString),
    ArtistTop(SharedString),
    Album(SharedString),
    Genre(SharedString),
    Playlist(SharedString),
    Mix(SharedString),
    Liked,
    Songs,
    PublicPlaylist(SharedString),
}

impl From<&navia_core::queue_order::SourceLink> for LinkTarget {
    fn from(link: &navia_core::queue_order::SourceLink) -> Self {
        use navia_core::queue_order::SourceLink as L;
        match link {
            L::Album(id) => Self::Album(id.clone().into()),
            L::Playlist(id) => Self::Playlist(id.clone().into()),
            L::Artist(id) => Self::Artist(id.clone().into()),
            L::ArtistTop(id) => Self::ArtistTop(id.clone().into()),
            L::Genre(name) => Self::Genre(name.clone().into()),
            L::Mix(id) => Self::Mix(id.clone().into()),
            L::Liked => Self::Liked,
            L::Songs => Self::Songs,
            L::PublicPlaylist(id) => Self::PublicPlaylist(id.clone().into()),
        }
    }
}

impl Shell {
    /// sized to its text so only the text reacts; cut short, its full text is its tip. `key` must be unique in the frame.
    pub fn link(&mut self, key: (&'static str, usize), text: SharedString, target: Option<LinkTarget>, color: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        // room above and below, taken back with margins, so a short name is easy to hit without moving.
        let pad = t.s(3.0);
        let base = div().id(key).min_w(px(0.0)).truncate().text_color(color).py(pad).my(-pad).child(text.clone()).full_text_tip(&t, text);
        let Some(target) = target else { return base.into_any_element() };
        base
            .link_cursor()
            .hover(|s| s.underline())
            // The row underneath must not take this press as the start of a drag.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &gpui::MouseDownEvent, _, _| {
                let m = event.modifiers;
                if !(m.shift || m.control || m.platform) {
                    this.link_pressed = Some(std::time::Instant::now());
                }
            }))
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                let m = event.modifiers();
                // Ctrl or Shift on a link extends the selection, as anywhere else in the row.
                if m.secondary(cx) || m.shift {
                    return;
                }
                cx.stop_propagation();
                this.link_pressed = None;
                this.follow_link(target.clone(), cx);
            }))
            .into_any_element()
    }

    /// from the mini player, the full window comes back on that page.
    pub fn follow_link(&mut self, target: LinkTarget, cx: &mut Context<Self>) {
        match target {
            LinkTarget::Artist(id) => self.navigate(Route::Artist(id), cx),
            LinkTarget::ArtistTop(id) => self.navigate(Route::ArtistTop(id), cx),
            LinkTarget::Album(id) => self.navigate(Route::Album(id), cx),
            LinkTarget::Genre(name) => self.open_genre(name, cx),
            LinkTarget::Playlist(id) => self.navigate(Route::Playlist(id), cx),
            LinkTarget::Mix(id) => self.navigate(Route::Mix(id), cx),
            LinkTarget::PublicPlaylist(id) => self.navigate(Route::SpotifyPlaylist(id), cx),
            LinkTarget::Liked => self.navigate(Route::Liked, cx),
            LinkTarget::Songs => self.open_all_songs(cx),
        }
        self.mini_follow_link(cx);
    }

    /// comma-separated; each a link when the library knows them.
    pub fn artist_links(&mut self, key: (&'static str, usize), song: &Song, color: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let names: Vec<SharedString> = if song.artists.len() > 1 { song.artists.clone() } else { vec![song.artist.clone()] };
        let mut pieces = Vec::new();
        for (k, name) in names.into_iter().enumerate() {
            if k > 0 {
                pieces.push((SharedString::from(", "), None));
            }
            let target = self.artist_named(&name).map(|a| LinkTarget::Artist(a.id.clone()));
            pieces.push((name, target));
        }
        self.link_list(key, pieces, color, cx)
    }

    /// A credit line like "A, B & C", with each known artist as its own link and the separators
    /// as plain text. A credit the library knows as one artist is one link.
    pub fn artist_name_links(&mut self, key: (&'static str, usize), credit: &SharedString, color: Hsla, cx: &mut Context<Self>) -> AnyElement {
        if let Some(a) = self.artist_named(credit) {
            let target = Some(LinkTarget::Artist(a.id.clone()));
            return self.link_list(key, vec![(credit.clone(), target)], color, cx);
        }
        let pieces = split_credit(credit)
            .into_iter()
            .map(|(piece, is_name)| {
                let target = is_name.then(|| self.artist_named(&SharedString::from(piece.clone())).map(|a| LinkTarget::Artist(a.id.clone()))).flatten();
                (SharedString::from(piece), target)
            })
            .collect();
        self.link_list(key, pieces, color, cx)
    }

    fn link_list(&mut self, key: (&'static str, usize), pieces: Vec<(SharedString, Option<LinkTarget>)>, color: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let id = list_key(key);
        let mut text = String::new();
        let mut links: Vec<(std::ops::Range<usize>, LinkTarget)> = Vec::new();
        for (piece, target) in pieces {
            let start = text.len();
            text.push_str(&piece);
            if let Some(target) = target {
                links.push((start..text.len(), target));
            }
        }
        let text = SharedString::from(text);
        let hovered = self.hovered_link.as_ref().filter(|(at, _)| *at == id).map(|(_, range)| range.clone());
        let underline = gpui::HighlightStyle { underline: Some(gpui::UnderlineStyle { thickness: px(crate::theme::size::LINK_UNDERLINE), ..Default::default() }), ..Default::default() };
        let styled = gpui::StyledText::new(text.clone()).with_highlights(hovered.clone().map(|range| (range, underline)));
        let layout = styled.layout().clone();
        let links = std::rc::Rc::new(links);
        let link_at = move |position: gpui::Point<gpui::Pixels>| -> Option<(std::ops::Range<usize>, LinkTarget)> {
            let index = layout.index_for_position(position).ok()?;
            links.iter().find(|(range, _)| range.contains(&index)).cloned()
        };
        let link_at = std::rc::Rc::new(link_at);
        let pad = t.s(3.0);
        div()
            .id(id.clone())
            .min_w(px(0.0))
            .truncate()
            .text_color(color)
            .py(pad)
            .my(-pad)
            .child(styled)
            .full_text_tip(&t, text)
            .when(hovered.is_some(), |d| d.link_cursor())
            .on_mouse_move({
                let (id, link_at) = (id.clone(), link_at.clone());
                cx.listener(move |this, event: &gpui::MouseMoveEvent, _, cx| {
                    let over = link_at(event.position).map(|(range, _)| (id.clone(), range));
                    let mine = this.hovered_link.as_ref().is_some_and(|(at, _)| *at == id);
                    if (over.is_some() || mine) && this.hovered_link != over {
                        this.hovered_link = over;
                        cx.notify();
                    }
                })
            })
            .on_hover({
                let id = id.clone();
                cx.listener(move |this, inside: &bool, _, cx| {
                    if !*inside && this.hovered_link.as_ref().is_some_and(|(at, _)| *at == id) {
                        this.hovered_link = None;
                        cx.notify();
                    }
                })
            })
            .on_mouse_down(MouseButton::Left, {
                let link_at = link_at.clone();
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                    let m = event.modifiers;
                    if !(m.shift || m.control || m.platform) && link_at(event.position).is_some() {
                        this.link_pressed = Some(std::time::Instant::now());
                    }
                })
            })
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                let m = event.modifiers();
                if m.secondary(cx) || m.shift {
                    return;
                }
                let Some((_, target)) = event.mouse_position().and_then(|at| link_at(at)) else { return };
                cx.stop_propagation();
                this.link_pressed = None;
                this.follow_link(target, cx);
            }))
            .into_any_element()
    }

    pub fn album_link(&mut self, key: (&'static str, usize), song: &Song, color: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let target = (!song.album_id.is_empty()).then(|| LinkTarget::Album(song.album_id.clone()));
        self.link(key, song.album.clone(), target, color, cx)
    }

    pub fn genre_link(&mut self, key: (&'static str, usize), song: &Song, color: Hsla, cx: &mut Context<Self>) -> AnyElement {
        let target = (!song.genre.trim().is_empty()).then(|| LinkTarget::Genre(song.genre.clone()));
        self.link(key, song.genre.clone(), target, color, cx)
    }
}

fn list_key(key: (&'static str, usize)) -> gpui::ElementId {
    gpui::ElementId::Name(format!("{}-list-{}", key.0, key.1).into())
}

/// in order.
pub fn split_credit(credit: &str) -> Vec<(String, bool)> {
    const SEPARATORS: [&str; 6] = [", ", " & ", " feat. ", " ft. ", " featuring ", " x "];
    let mut out = Vec::new();
    let mut rest = credit;
    loop {
        let next = SEPARATORS.iter().filter_map(|sep| rest.find(sep).map(|i| (i, *sep))).min_by_key(|(i, _)| *i);
        match next {
            Some((i, sep)) if i > 0 => {
                out.push((rest[..i].to_string(), true));
                out.push((sep.to_string(), false));
                rest = &rest[i + sep.len()..];
            }
            _ => {
                if !rest.is_empty() {
                    out.push((rest.to_string(), true));
                }
                return out;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn credits_split_into_names() {
        let parts = super::split_credit("A$AP Rocky, Imogen Heap & Clams Casino");
        let names: Vec<&str> = parts.iter().filter(|p| p.1).map(|p| p.0.as_str()).collect();
        assert_eq!(names, ["A$AP Rocky", "Imogen Heap", "Clams Casino"]);
        assert_eq!(super::split_credit("Sade"), vec![("Sade".to_string(), true)]);
    }
}
