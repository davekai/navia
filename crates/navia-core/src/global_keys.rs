//! shortcuts that work while another app is in front: the actions offered, and which keys may take them.
//! each app reads its own key codes and the keys its system reserves, the rest is here.

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum GlobalAction {
    VolumeUp,
    VolumeDown,
    Mute,
    PlayPause,
    Next,
    Previous,
    Shuffle,
    Repeat,
    Autoplay,
    PrivateMode,
    Equalizer,
    Reverb,
    Discord,
    Favorite,
    SuggestLess,
    SeekBack,
    SeekForward,
    MiniPlayer,
    FullScreenPlayer,
    PlayerPosition,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GlobalGroup {
    Basics,
    Switches,
    CurrentSong,
    Windows,
}

impl GlobalGroup {
    pub const ALL: [GlobalGroup; 4] = [GlobalGroup::Basics, GlobalGroup::Switches, GlobalGroup::CurrentSong, GlobalGroup::Windows];
}

impl GlobalAction {
    /// in the list's order.
    pub const ALL: [GlobalAction; 20] = [
        GlobalAction::VolumeUp,
        GlobalAction::VolumeDown,
        GlobalAction::Mute,
        GlobalAction::PlayPause,
        GlobalAction::Next,
        GlobalAction::Previous,
        GlobalAction::Shuffle,
        GlobalAction::Repeat,
        GlobalAction::Autoplay,
        GlobalAction::PrivateMode,
        GlobalAction::Equalizer,
        GlobalAction::Reverb,
        GlobalAction::Discord,
        GlobalAction::Favorite,
        GlobalAction::SuggestLess,
        GlobalAction::SeekBack,
        GlobalAction::SeekForward,
        GlobalAction::MiniPlayer,
        GlobalAction::FullScreenPlayer,
        GlobalAction::PlayerPosition,
    ];

    /// the saved name, the same in both apps.
    pub fn id(self) -> &'static str {
        match self {
            GlobalAction::VolumeUp => "volumeUp",
            GlobalAction::VolumeDown => "volumeDown",
            GlobalAction::Mute => "mute",
            GlobalAction::PlayPause => "playPause",
            GlobalAction::Next => "next",
            GlobalAction::Previous => "previous",
            GlobalAction::Shuffle => "shuffle",
            GlobalAction::Repeat => "repeat",
            GlobalAction::Autoplay => "autoplay",
            GlobalAction::PrivateMode => "privateMode",
            GlobalAction::Equalizer => "equalizer",
            GlobalAction::Reverb => "reverb",
            GlobalAction::Discord => "discord",
            GlobalAction::Favorite => "favorite",
            GlobalAction::SuggestLess => "suggestLess",
            GlobalAction::SeekBack => "seekBack",
            GlobalAction::SeekForward => "seekForward",
            GlobalAction::MiniPlayer => "miniPlayer",
            GlobalAction::FullScreenPlayer => "fullScreenPlayer",
            GlobalAction::PlayerPosition => "playerPosition",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    pub fn group(self) -> GlobalGroup {
        use GlobalAction::*;
        match self {
            VolumeUp | VolumeDown | Mute | PlayPause | Next | Previous => GlobalGroup::Basics,
            Shuffle | Repeat | Autoplay | PrivateMode | Equalizer | Reverb | Discord => GlobalGroup::Switches,
            Favorite | SuggestLess | SeekBack | SeekForward => GlobalGroup::CurrentSong,
            MiniPlayer | FullScreenPlayer | PlayerPosition => GlobalGroup::Windows,
        }
    }

    /// what a keyboard's media keys already do through the system.
    pub fn media_key(self) -> bool {
        matches!(self, GlobalAction::PlayPause | GlobalAction::Next | GlobalAction::Previous)
    }
}

/// generic modifiers: left and right are the same. `meta` is ⌘ on the Mac and the Windows key elsewhere.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

impl Mods {
    pub fn is_empty(self) -> bool {
        !(self.ctrl || self.alt || self.shift || self.meta)
    }

    /// an in-app shortcut with one of these is taken by a global key of the same keys, since the global key wins.
    /// keys without them only act inside a list, a player view or Roundup.
    pub fn commands(self) -> bool {
        self.ctrl || self.alt || self.meta
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyKind {
    /// letters, digits, Space, Return or Enter, Tab, Delete or Backspace and punctuation.
    Typing,
    /// F keys, arrows, Home and End, Page Up and Down, Insert, Forward Delete, keypad keys and the like.
    Free,
    Escape,
    Modifier,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Record,
    /// Esc alone stops recording.
    Cancel,
    /// a modifier alone: recording waits for the key.
    Wait,
    NeedsModifier,
}

/// the rule every platform shares. the system's reserved keys and keys already taken are checked after a `Record`.
pub fn verdict(kind: KeyKind, mods: Mods) -> Verdict {
    match kind {
        KeyKind::Modifier => Verdict::Wait,
        KeyKind::Escape if mods.is_empty() => Verdict::Cancel,
        KeyKind::Typing if mods.is_empty() => Verdict::NeedsModifier,
        _ => Verdict::Record,
    }
}

/// a recorded key: modifiers and the platform's own key code.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Combo {
    pub mods: Mods,
    pub code: u32,
}

impl Combo {
    /// saved as `ctrl+alt+shift+meta+<code>`, only the modifiers held.
    pub fn to_text(self) -> String {
        let m = self.mods;
        let mut text = String::new();
        for (on, name) in [(m.ctrl, "ctrl"), (m.alt, "alt"), (m.shift, "shift"), (m.meta, "meta")] {
            if on {
                text.push_str(name);
                text.push('+');
            }
        }
        text.push_str(&self.code.to_string());
        text
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut mods = Mods::default();
        let mut parts = text.split('+').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                return part.parse().ok().map(|code| Combo { mods, code });
            }
            match part {
                "ctrl" => mods.ctrl = true,
                "alt" => mods.alt = true,
                "shift" => mods.shift = true,
                "meta" => mods.meta = true,
                _ => return None,
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods { ctrl: false, alt: false, shift: false, meta: false };
    const SHIFT: Mods = Mods { ctrl: false, alt: false, shift: true, meta: false };
    const CTRL_ALT: Mods = Mods { ctrl: true, alt: true, shift: false, meta: false };

    #[test]
    fn typing_keys_need_a_modifier_and_shift_is_enough() {
        assert_eq!(verdict(KeyKind::Typing, NONE), Verdict::NeedsModifier);
        assert_eq!(verdict(KeyKind::Typing, SHIFT), Verdict::Record);
        assert_eq!(verdict(KeyKind::Typing, CTRL_ALT), Verdict::Record);
    }

    #[test]
    fn other_keys_stand_alone() {
        assert_eq!(verdict(KeyKind::Free, NONE), Verdict::Record);
        assert_eq!(verdict(KeyKind::Free, SHIFT), Verdict::Record);
    }

    #[test]
    fn esc_alone_cancels_and_modifiers_alone_wait() {
        assert_eq!(verdict(KeyKind::Escape, NONE), Verdict::Cancel);
        assert_eq!(verdict(KeyKind::Escape, CTRL_ALT), Verdict::Record);
        assert_eq!(verdict(KeyKind::Modifier, CTRL_ALT), Verdict::Wait);
    }

    #[test]
    fn only_command_modifiers_clash_with_in_app_keys() {
        assert!(!NONE.commands());
        assert!(!SHIFT.commands());
        assert!(CTRL_ALT.commands());
    }

    #[test]
    fn combos_round_trip() {
        for combo in [Combo { mods: CTRL_ALT, code: 75 }, Combo { mods: NONE, code: 0 }, Combo { mods: Mods { ctrl: true, alt: true, shift: true, meta: true }, code: 122 }] {
            assert_eq!(Combo::parse(&combo.to_text()), Some(combo));
        }
        assert_eq!(Combo::parse("ctrl+alt+75"), Some(Combo { mods: CTRL_ALT, code: 75 }));
        assert_eq!(Combo::parse("hyper+75"), None);
        assert_eq!(Combo::parse("ctrl+"), None);
        assert_eq!(Combo::parse(""), None);
    }

    #[test]
    fn ids_are_unique_and_found_again() {
        for action in GlobalAction::ALL {
            assert_eq!(GlobalAction::from_id(action.id()), Some(action));
        }
        let groups: Vec<_> = GlobalAction::ALL.iter().map(|a| a.group()).collect();
        let mut seen = groups.clone();
        seen.dedup();
        assert_eq!(seen, GlobalGroup::ALL.to_vec(), "each group's actions sit together, in order");
    }
}
