import AppKit
import notify
import Synchronization
import SwiftUI

/// A color usable from both SwiftUI and AppKit.
struct RGBA: Equatable, Sendable {
    var r, g, b, a: Double

    nonisolated init(_ r: Double, _ g: Double, _ b: Double, _ a: Double = 1) {
        self.r = r; self.g = g; self.b = b; self.a = a
    }

    /// `#rrggbb`, with or without the leading `#`.
    init?(hex: String) {
        let s = hex.hasPrefix("#") ? String(hex.dropFirst()) : hex
        guard s.count == 6, let v = UInt32(s, radix: 16) else { return nil }
        self.init(Double((v >> 16) & 255) / 255, Double((v >> 8) & 255) / 255, Double(v & 255) / 255)
    }

    /// CSS `rgb(r g b / a)` with 0-255 channels.
    static func css(_ r: Double, _ g: Double, _ b: Double, _ a: Double = 1) -> RGBA {
        RGBA(r / 255, g / 255, b / 255, a)
    }

    /// CSS `hsl(h s% l%)`.
    static func hsl(_ h: Double, _ s: Double, _ l: Double) -> RGBA {
        let hue = h.truncatingRemainder(dividingBy: 360) + (h < 0 ? 360 : 0)
        let c = (1 - abs(2 * l - 1)) * s
        let x = c * (1 - abs((hue / 60).truncatingRemainder(dividingBy: 2) - 1))
        let m = l - c / 2
        let (r, g, b): (Double, Double, Double)
        switch hue {
        case ..<60: (r, g, b) = (c, x, 0)
        case ..<120: (r, g, b) = (x, c, 0)
        case ..<180: (r, g, b) = (0, c, x)
        case ..<240: (r, g, b) = (0, x, c)
        case ..<300: (r, g, b) = (x, 0, c)
        default: (r, g, b) = (c, 0, x)
        }
        return RGBA(r + m, g + m, b + m)
    }

    nonisolated var color: Color { Color(.sRGB, red: r, green: g, blue: b, opacity: a) }
    var ns: NSColor { NSColor(srgbRed: r, green: g, blue: b, alpha: a) }

    func opacity(_ value: Double) -> RGBA { RGBA(r, g, b, value) }

    /// CSS `color-mix(in srgb, self amount, other)`.
    nonisolated func mixed(with other: RGBA, amount: Double) -> RGBA {
        RGBA(r * amount + other.r * (1 - amount), g * amount + other.g * (1 - amount), b * amount + other.b * (1 - amount), a * amount + other.a * (1 - amount))
    }

    nonisolated var luminance: Double {
        func channel(_ c: Double) -> Double { c <= 0.03928 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4) }
        return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
    }

    nonisolated func contrast(against other: RGBA) -> Double {
        let (a, b) = (luminance, other.luminance)
        return (max(a, b) + 0.05) / (min(a, b) + 0.05)
    }

    /// APCA (SAPC/APCA-W3 0.0.98G) constants for perceptual lightness contrast. WCAG 2 ratios favor black on
    /// mid-tones, where white reads better. GPUI's color.rs uses the same constants.
    private enum APCA {
        static let trc = 2.4, rCo = 0.2126729, gCo = 0.7151522, bCo = 0.072175
        static let blkThrs = 0.022, blkClmp = 1.414
        static let normBG = 0.56, normTXT = 0.57, revTXT = 0.62, revBG = 0.65
        static let scale = 1.14, loOffset = 0.027, loClip = 0.1, deltaYmin = 0.0005
    }

    /// APCA's screen luminance, with its soft clamp near black.
    private var apcaY: Double {
        let y = APCA.rCo * pow(r, APCA.trc) + APCA.gCo * pow(g, APCA.trc) + APCA.bCo * pow(b, APCA.trc)
        return y < APCA.blkThrs ? y + pow(APCA.blkThrs - y, APCA.blkClmp) : y
    }

    /// APCA lightness contrast (Lc) as text on `background`: positive for dark on light, negative for light on dark.
    func apcaLc(on background: RGBA) -> Double {
        let (t, b) = (apcaY, background.apcaY)
        if abs(b - t) < APCA.deltaYmin { return 0 }
        if b > t {
            let s = (pow(b, APCA.normBG) - pow(t, APCA.normTXT)) * APCA.scale
            return s < APCA.loClip ? 0 : (s - APCA.loOffset) * 100
        }
        let s = (pow(b, APCA.revBG) - pow(t, APCA.revTXT)) * APCA.scale
        return s > -APCA.loClip ? 0 : (s + APCA.loOffset) * 100
    }
}

/// The design tokens, with the same names and meanings as GPUI's `theme.rs`. Sizes are CSS pixels rendered at
/// 87.5%, so every size goes through `px`: 16 becomes 14 points.
///
/// `zoom` is the Interface size setting, 1 at 100%. `RootView` rebuilds the page when it changes.
enum T {
    static var zoom: CGFloat = 1
    static let baseScale: CGFloat = 0.875 * 0.95
    static var scale: CGFloat { baseScale * zoom }
    static func px(_ value: CGFloat) -> CGFloat { value * scale }
    static func pt(_ value: CGFloat) -> CGFloat { value * baseScale / 0.875 * zoom }
    static func textStyle(_ points: CGFloat) -> CGFloat { points * zoom }
    /// a size taken from a system control, in its points at 100%.
    static func systemPt(_ points: CGFloat) -> CGFloat { points * zoom }
    static func displayText(_ value: CGFloat) -> CGFloat { (value * baseScale).rounded() * zoom }

    static let bg = RGBA(hex: "171718")!
    static let panel = RGBA(hex: "1f1f21")!
    static let panelGlass = RGBA.css(31, 31, 33, 0.7)
    /// The page color inside the sidebar's glass, Mac only. The system glass lifts itself much more while the window
    /// is inactive, so this keeps the sidebar a few levels above the window color either way.
    static let panelGlassVeil = bg.opacity(0.25)
    static let panelGlassVeilInactive = bg.opacity(0.6)
    static let panel2 = RGBA(hex: "2a2a2d")!
    static let row = RGBA.css(255, 255, 255, 0.07)
    static let danger = RGBA(hex: "e5484d")!
    static let hover = RGBA.css(255, 255, 255, 0.10)
    static let rowSelectedMuted = RGBA.css(255, 255, 255, 0.16)
    static let hoverInk = t1
    static let pressDim = 0.7
    /// A disabled control keeps its shape and colors at this opacity.
    static let disabledOpacity = 0.4
    static let iconDisabled = 0.3
    /// a section that does nothing while its switch is off, like the Equalizer's controls.
    static let sectionOffOpacity = 0.45
    /// The player's mode buttons at rest, and disabled.
    static let modeRest = 0.62
    static let modeDisabled = 0.35
    static var modeDot: CGFloat { px(4) }
    static let smartSparkle: CGFloat = 0.5
    static let smartSparkleOut: CGFloat = 0.22
    static var recommendedGlyph: CGFloat { px(11) }
    static var recommendedGap: CGFloat { px(3) }
    static var sleepBadgeH: CGFloat { px(18) }
    static var sleepBadgePad: CGFloat { px(4) }
    /// `--icon-rest`: an icon button's resting opacity. `switcherRest`: an unselected player view switcher segment.
    static let iconRest = 0.88
    static let switcherRest = 0.85
    /// Play and skip don't grow while motion is reduced (`Motion`).
    nonisolated static var hoverGrow: CGFloat { Motion.isReduced ? 1 : 1.08 }
    nonisolated static let pressShrink: CGFloat = 0.94
    /// `PressPhase` scales, in the bar and the full screen player.
    nonisolated static let pressHold: CGFloat = 0.86
    nonisolated static let pressSquash: CGFloat = 0.72
    nonisolated static let pressOver: CGFloat = 1.08
    /// `--press`: a hovered button while it's held down.
    static let press = RGBA.css(255, 255, 255, 0.16)
    /// `--active-fill`, `--active-fill-size`, `--active-fill-pad`: behind a held player control (`ActiveFill`).
    static let activeFill = RGBA(0, 0, 0, 0.22)
    static let activeFillSize: CGFloat = 1.7
    /// `--active-fill-start`, `--active-fill-grow`, `--active-fill-fade`: the held fill's starting share of its size, and seconds.
    nonisolated static let activeFillStart: CGFloat = 0.9
    nonisolated static let activeFillGrow = 0.25
    nonisolated static let activeFillFade = 0.25
    static var activeFillPad: CGFloat { px(3) }
    static let line = RGBA.css(255, 255, 255, 0.08)

    /// Text and icon ink: 90%, 68% and 57% white.
    static let t1 = RGBA.css(255, 255, 255, 0.90)
    static let t2 = RGBA.css(255, 255, 255, 0.68)
    static let t3 = RGBA.css(255, 255, 255, 0.57)
    /// Pure white for titles, the selected sidebar row, tab and segment, and the sorted column.
    static let tEm = RGBA(1, 1, 1)
    /// `--t-nav`: sidebar rows, label and icon in one ink, and the sidebar's other small labels. `--t-nav-section`: the
    /// sidebar's headings and their chevrons. `--t-section`: other section headings.
    static let tNav = tEm
    static let tNavSection = tEm
    static let tInactive = RGBA.css(255, 255, 255, 0.36)
    static let tInactiveGlyph = RGBA.css(255, 255, 255, 0.24)
    static let selectedInactive = row
    static func chromeInk(_ ink: RGBA, inactive: Bool) -> RGBA { inactive ? tInactive : ink }
    static let tSection = t3
    /// Text and icons over artwork or the cover-tinted player, and slider thumbs.
    static let tOnArt = RGBA(1, 1, 1)
    static let knob = RGBA(1, 1, 1)
    /// The bottom bar is neutral, never the cover tint: its title, its glyphs and secondary text, and its
    /// unplayed track.
    static let barTitle = t1
    static let barInk = t2
    static let barTrack = RGBA.css(255, 255, 255, 0.22)
    /// The unplayed track in the dock and the expanded player.
    static let playerTrack = RGBA.css(0, 0, 0, 0.2)
    /// The expanded player's text scrim: wide, soft and light so it never reads as a box.
    static var glowScrimReach: CGFloat { px(96) }
    static var glowScrimBlur: CGFloat { px(64) }
    static let glowScrimMax = 0.32
    static var headShadeH: CGFloat { px(100) }
    static let headShadeHold = 0.5
    static let headShadeMax = 0.5

    static let glass = RGBA.css(58, 58, 62, 0.46)
    static let glassOn = RGBA.css(255, 255, 255, 0.12)
    static let glassEdge = RGBA.css(255, 255, 255, 0.16)
    /// A flat glass fill under the pointer and held down, and the line between segments of a glass group.
    static let glassHover = RGBA.css(92, 92, 98, 0.52)
    static let glassDivider = RGBA.css(255, 255, 255, 0.22)
    /// Behind a dialog and the sidebar drawer.
    static let scrim = RGBA(0, 0, 0, 0.45)
    /// the sign-in and prompt cards' tint, for the surfaces on the system's glass (menus, popovers, the bar),
    /// only offscreen check images draw it.
    static let floatGlass = RGBA.css(38, 38, 42, 0.82)
    static let dialogFill = panel
    /// `--menu-glass`: menus and popovers; on the system's glass, so only offscreen check images draw it.
    static let menuGlass = RGBA.css(50, 50, 50, 0.69)
    /// download marks (`--download-*`): the ring's track, a waiting download, the mark, the glyph and the gap before a mark.
    static let downloadTrack = RGBA.css(255, 255, 255, 0.22)
    static var downloadPaused: RGBA { t3 }
    static var downloadMark: CGFloat { px(14) }
    static var downloadGlyph: CGFloat { px(20) }
    static var downloadMarkGap: CGFloat { px(6) }
    /// The room above each queue section heading.
    static var queueSectionGap: CGFloat { px(14) }
    static let queueLineInk = 0.7
    static let queueTimeInk = 0.65
    static let queueAutoDim = 0.6
    static let queueFindingRows = 3
    /// A placeholder row's two text lines as quiet blocks: height, gap, and widths as fractions of the row.
    static var rowPlaceholderLine: CGFloat { px(9) }
    static var rowPlaceholderGap: CGFloat { px(8) }
    static let rowPlaceholderTitleW: CGFloat = 0.55
    static let rowPlaceholderArtistW: CGFloat = 0.35
    static let lateShelfPlaceholders = 6
    static var queueRemoveW: CGFloat { px(28) }
    static var queueRowGlyph: CGFloat { px(13) }
    static var queueHeadIcon: CGFloat { px(18) }
    /// Listening Now rows: the cover beside each person, and the live mark's three accent bars.
    static var personArt: CGFloat { px(30) }
    static var liveMarkH: CGFloat { px(10) }
    static var liveBarW: CGFloat { px(2) }
    static var liveBarGap: CGFloat { px(1.5) }
    /// A Spotify friend's row: the friend mark on the avatar's corner, and initials when there's no avatar.
    static var friendMark: CGFloat { px(13) }
    static var friendMarkGlyph: CGFloat { px(8) }
    static var friendInitials: CGFloat { displayText(11) }
    static var queueHeadGap: CGFloat { px(8) }
    /// A dialog's width, padding, gaps, and button padding.
    static var dialogW: CGFloat { px(420) }
    /// The sheet variant of a dialog (Get Info) and its info rows.
    static var sheetW: CGFloat { px(560) }
    static var sheetMaxH: CGFloat { px(780) }
    static var settingsMaxW: CGFloat { px(900) }
    static var infoArt: CGFloat { px(88) }
    static var infoLabelW: CGFloat { px(148) }
    static var infoRowPadY: CGFloat { px(9) }
    static var infoRowPadX: CGFloat { px(14) }
    static var infoSectionGap: CGFloat { px(18) }
    /// The cover sheet (an artist's About). Focus and fade positions are fractions of the picture's height.
    static var sheetCoverH: CGFloat { px(420) }
    static var sheetCoverOverlap: CGFloat { px(120) }
    static let sheetCoverFocusY: CGFloat = 0.22
    static let sheetCoverFadeFrom: CGFloat = 0.45
    /// the sheet with Apple's picture of the artist on top, square across it: where the text starts over it, as a share
    /// of the sheet's width.
    static let sheetPortraitTextTop: CGFloat = 0.69
    static var sheetSectionGap: CGFloat { px(22) }
    static var sheetLabelGap: CGFloat { px(8) }
    /// the Keyboard Shortcuts list: a row's text to its keys, alternative keys apart, a group's head over its rows,
    /// the In Other Apps title over its groups and that part below the app's own, a glyph key's size to the text's, and the
    /// fn key's globe to its key.
    static var shortcutRowGap: CGFloat { px(16) }
    static var shortcutKeyGap: CGFloat { px(10) }
    static var shortcutHeadGap: CGFloat { px(4) }
    static var shortcutTitleGap: CGFloat { px(16) }
    static var shortcutPartGap: CGFloat { px(40) }
    static let shortcutGlyphScale: CGFloat = 0.85
    static var shortcutGlyphGap: CGFloat { px(1) }
    /// a shortcut field: its width, its clear mark's inset and the room the text leaves for it.
    static var keyFieldW: CGFloat { px(140) }
    static var keyClearInset: CGFloat { px(8) }
    static var keyClearRoom: CGFloat { px(26) }
    static var importStatusGap: CGFloat { px(8) }
    static var importToolsGap: CGFloat { px(12) }
    static var importRowGap: CGFloat { px(12) }
    static let spinnerGlyph: CGFloat = 0.92
    static var spinnerButton: CGFloat { px(16) }
    static var spinnerField: CGFloat { px(18) }
    static var pageSpinner: CGFloat { px(28) }
    nonisolated static let pageSpinnerDelay = 0.3
    static var refreshGlyph: CGFloat { px(17) }
    static var importSpinner: CGFloat { px(15) }
    static var importStatusIcon: CGFloat { px(15) }
    static var importLinkGlyph: CGFloat { px(18) }
    static var serviceMark: CGFloat { px(21) }
    static var serviceMarkGap: CGFloat { px(8) }
    static var syncBadgeGap: CGFloat { px(4) }
    static var syncBadgePadX: CGFloat { px(8) }
    static var syncBadgePadY: CGFloat { px(2) }
    static var syncBadgeGlyph: CGFloat { px(10) }
    static let syncOffOpacity = 0.4
    static var missingTagGap: CGFloat { px(10) }
    static var importModeW: CGFloat { px(150) }
    static let spotifyFill = RGBA(hex: "1ed760")!
    static let spotifyInk = RGBA(0, 0, 0)
    static var checkboxSize: CGFloat { px(20) }
    static var checkboxR: CGFloat { rXS }
    static var checkboxGlyph: CGFloat { px(13) }
    static var settingsChoiceW: CGFloat { px(240) }
    /// a hovered link's underline and its gap below the baseline.
    static var linkUnderline: CGFloat { px(1) }
    static var linkUnderlineGap: CGFloat { px(2) }
    static var dialogPad: CGFloat { px(22) }
    static var dialogGap: CGFloat { px(14) }
    static var dialogActionsGap: CGFloat { px(10) }
    static var dialogActionsTop: CGFloat { px(4) }
    /// the New Playlist cover row (`--cover-pick-*`).
    static var coverPickSize: CGFloat { px(200) }
    static var coverPickGap: CGFloat { px(14) }
    static var coverPickArrowInset: CGFloat { px(10) }
    static var coverPickRingW: CGFloat { px(3) }
    static var coverPickRingGap: CGFloat { px(3) }
    static var coverPickUploadIcon: CGFloat { px(28) }
    static var coverPickUploadGap: CGFloat { px(8) }
    static var coverPickDot: CGFloat { px(7) }
    static var coverPickDotGap: CGFloat { px(10) }
    static var coverPickPagerTop: CGFloat { px(10) }
    static var coverPickPagerIcon: CGFloat { px(13) }
    /// `--field-pad`: a text field's side padding. `--focus-ring`: the 2 pt accent ring outside a focused field.
    static var fieldPad: CGFloat { px(15) }
    static let focusRingWidth: CGFloat = 2
    /// Every floating panel's corners.
    static var rFloat: CGFloat { px(16) }
    /// A menu's submenu (Add to Playlist). Mac menus are native, so only the width is used, for the filter field.
    static var submenuW: CGFloat { px(260) }
    /// native menus keep the system's size at every Interface size, so these don't go through `px`. the quick row's
    /// squares (`--menu-quick-size`) spread over the content width, never closer than `menuQuickGapRatio` of a square.
    static let menuIcon: CGFloat = 14
    /// the box every menu icon sits in, so titles line up whatever the symbol's width.
    static let menuIconCell = CGSize(width: 20, height: 16)
    static let menuIconFitW: CGFloat = 16
    static let menuContentInset: CGFloat = 14
    /// `--menu-text`, `--menu-detail-text`: the system menu's own sizes, for rows the app draws into a native menu.
    static let menuText: CGFloat = 13
    static let menuDetailText: CGFloat = 11
    /// `--menu-header-w`, `--menu-avatar`, `--menu-gap`: the account menu's header row (`menuHeaderH` tall).
    static let menuHeaderW: CGFloat = 260
    static let menuHeaderH: CGFloat = 48
    static let menuAvatar: CGFloat = 30
    static let menuGap: CGFloat = 10
    static let menuButtonGap: CGFloat = 4
    static let menuQuickGapRatio: CGFloat = 0.4
    static let menuQuickSize: CGFloat = 34
    static let menuQuickIconRatio: CGFloat = 20.0 / 42
    static let menuQuickPadTop: CGFloat = 5
    static let menuQuickPadBottom: CGFloat = 4
    static let menuQuickRadius: CGFloat = 8
    /// the icon-only menu buttons' own tooltip: delay in seconds when the system sets none, padding, gap under the button.
    static let menuTipDelay = 0.6
    static var menuTipPadX: CGFloat { px(7) }
    static var menuTipPadY: CGFloat { px(3) }
    static var menuTipGap: CGFloat { px(4) }
    static var menuTipRadius: CGFloat { px(5) }
    static let menuFindH: CGFloat = 24
    static let menuFindSpace: CGFloat = 8
    static let menuFindRadius: CGFloat = 7
    static let menuFindPad: CGFloat = 8
    static let menuFindGlyph: CGFloat = 12
    static let menuFindGap: CGFloat = 6
    /// `--pop-w`, `--pop-max-h`: the anchored popover; its content scrolls past the tallest.
    static var popW: CGFloat { px(380) }
    static var popMaxH: CGFloat { px(440) }
    /// `--quality-pop-*`: the quality badge's details, their widest, padding, column and row gaps, and distance from the
    /// badge and from the window's edge.
    static var qualityPopMaxW: CGFloat { px(400) }
    static var qualityPopPadTop: CGFloat { px(10) }
    static var qualityPopPadX: CGFloat { px(14) }
    static var qualityPopPadBottom: CGFloat { px(11) }
    static var qualityPopColGap: CGFloat { px(14) }
    static var qualityPopRowGap: CGFloat { px(7) }
    static var qualityPopGap: CGFloat { px(8) }
    static var qualityPopEdge: CGFloat { px(10) }
    static var updateGlyph: CGFloat { px(20) }
    static var updatePopW: CGFloat { px(500) }
    static var updatePopPad: CGFloat { px(22) }
    static var updatePopIcon: CGFloat { px(55) }
    static var updatePopGap: CGFloat { px(18) }
    static var updatePopHeadGap: CGFloat { px(15) }
    /// song filters: `--chip-*`, `--filter-*` and `--number-field-w`.
    static var chipH: CGFloat { px(32) }
    static var chipPad: CGFloat { px(13) }
    static var chipGlyph: CGFloat { px(12) }
    static var chipGap: CGFloat { px(6) }
    static var filterRowGap: CGFloat { px(16) }
    static var chipValueMaxW: CGFloat { px(180) }
    static var recentChipGap: CGFloat { px(8) }
    static var recentChipMaxW: CGFloat { px(240) }
    static let recentQueriesShown = 8
    static let recentOpenedShown = 6
    static let searchScopePage = 120
    static var filterPopW: CGFloat { px(300) }
    static var filterListMaxH: CGFloat { px(300) }
    static var numberFieldW: CGFloat { px(76) }
    /// The smart playlist editor's pills, rows, group indent, sort rows and limit field.
    static var smartFieldW: CGFloat { px(220) }
    static var smartOpW: CGFloat { px(175) }
    static var smartRowGap: CGFloat { px(8) }
    static var smartGroupIndent: CGFloat { px(14) }
    static var smartSortW: CGFloat { px(220) }
    static var smartSortLabelW: CGFloat { px(64) }
    static var smartLimitW: CGFloat { px(140) }
    /// A filter chip that's on: a light fill with dark ink.
    static let chipOn = RGBA.css(255, 255, 255, 1)
    static let onChip = RGBA.css(17, 17, 17, 1)
    /// The hue slider's saturation and lightness, those of the default accent, hsl(218 88.6% 65.7%).
    static let accentS = 0.886
    static let accentL = 0.657
    /// `SYSTEM_ACCENT_MIN_S`: below this saturation the system accent has no real hue (graphite).
    static let systemAccentMinS = 0.1
    /// `--accent-swatch`: an accent swatch in Settings.
    static var accentSwatch: CGFloat { px(26) }
    static let accentWheelCheckShadow = RGBA.css(0, 0, 0, 0.85)
    static var accentWheelCheckBlur: CGFloat { px(2) }
    static var sidebarHeadingAddGlyph: CGFloat { px(13) }
    static var sidebarHeadingAddBox: CGFloat { px(22) }
    /// `--sidebar-cover`, `--sidebar-cover-r`, `--sidebar-cover-glyph`: a sidebar playlist's cover and the play or pause glyph over it.
    static var sidebarCover: CGFloat { px(22) }
    static var sidebarCoverR: CGFloat { px(5) }
    static var sidebarCoverGlyph: CGFloat { px(12) }
    /// symbol sizes, each named for its place. GPUI's icons of the same name are drawn in their own box sizes.
    static var iconButtonGlyph: CGFloat { px(17) }
    static var pillGlyph: CGFloat { px(16) }
    static var menuButtonGlyph: CGFloat { px(16) }
    static var roundButtonGlyph: CGFloat { px(16) }
    static var editorButtonGlyph: CGFloat { px(14) }
    static var topNavGlyph: CGFloat { px(20) }
    static var searchPillGlyph: CGFloat { px(19) }
    static var filterSearchGlyph: CGFloat { px(13) }
    static var offlineGlyph: CGFloat { px(20) }
    static var popupGlyph: CGFloat { px(11) }
    static var selectCheckGlyph: CGFloat { px(13) }
    static var accentCheckGlyph: CGFloat { px(12) }
    static var disclosureGlyph: CGFloat { px(10) }
    static var sectionChevronGlyph: CGFloat { px(17) }
    static var settingsChevronGlyph: CGFloat { px(14) }
    static var rowChevronGlyph: CGFloat { px(12) }
    static var albumArtistChevronGlyph: CGFloat { px(16) }
    static var hiResGlyph: CGFloat { px(14) }
    static var discGlyph: CGFloat { px(15) }
    static var qualitySyncGlyph: CGFloat { px(9) }
    static var rowPlayGlyph: CGFloat { px(15) }
    static var tilePlayGlyph: CGFloat { px(17) }
    static var rowRemoveGlyph: CGFloat { px(9) }
    static var downloadsRowGlyph: CGFloat { px(13) }
    static var noticeGlyph: CGFloat { px(13) }
    static var copyGlyph: CGFloat { px(13) }
    static var queueOfferGlyph: CGFloat { px(12) }
    static var queueOfferCloseGlyph: CGFloat { px(10) }
    static var queueGripGlyph: CGFloat { px(15) }
    static var smartHeadGlyph: CGFloat { px(14) }
    static var smartWarningGlyph: CGFloat { px(15) }
    static var smartHintGlyph: CGFloat { px(13) }
    static var smartNoteGlyph: CGFloat { px(12) }
    static var smartPillGlyph: CGFloat { px(11) }
    static var smartPillCaretGlyph: CGFloat { px(9) }
    static var smartPopupActionGlyph: CGFloat { px(14) }
    static var infoSmartGlyph: CGFloat { px(12) }
    static var connectGlyph: CGFloat { px(16) }
    static var connectOptionGlyph: CGFloat { px(18) }
    static var spotifyConnectedGlyph: CGFloat { px(18) }
    static var dockHeadGlyph: CGFloat { px(18) }
    static var playerModeGlyph: CGFloat { px(24) }
    static var playerOutputGlyph: CGFloat { px(17) }
    static var playerViewGlyph: CGFloat { px(18) }
    static var playerVolumeGlyph: CGFloat { px(16) }
    static var playerStateGlyph: CGFloat { px(13) }
    static var fullScreenButtonGlyph: CGFloat { px(20) }
    /// `--search-clear`, `--search-clear-lg`, `--search-clear-sm`: the clear button at the end of a search field with text.
    static var searchClear: CGFloat { px(16) }
    static var searchClearLG: CGFloat { px(20) }
    static var searchClearSM: CGFloat { px(14) }
    /// `--search-pill-pad`, `--search-pill-gap`: a page's search pill, its side padding and the gap after its glyph.
    static var searchPillPad: CGFloat { px(15) }
    static var searchPillGap: CGFloat { px(9) }
    static var searchFieldW: CGFloat { px(384) }
    static var searchFieldWMid: CGFloat { px(260) }
    static var searchFieldMinW: CGFloat { px(120) }
    /// the system text field's own room each side of its text.
    static let fieldTextInset: CGFloat = 2
    static var settingsSectionGap: CGFloat { px(30) }
    static var settingsButtonsGap: CGFloat { px(10) }
    static var settingsCardR: CGFloat { px(14) }
    /// `--settings-text-min`: the least a Settings row's text keeps beside its control; narrower, the control goes under the text.
    static var settingsTextMin: CGFloat { px(240) }
    /// `--toast-gap`: how far a toast floats above the bottom of the content column (the window inset, or the bar).
    static var toastGap: CGFloat { px(32) }
    /// A toast's height and side padding. One with an action keeps the height, with a small button at the right.
    static var toastH: CGFloat { px(42) }
    static var toastPad: CGFloat { px(18) }
    /// Between an action button's icon and its label.
    static var buttonGap: CGFloat { px(8) }
    /// The small glass button, such as a toast's Undo.
    static var buttonSmallH: CGFloat { px(30) }
    static var buttonSmallPad: CGFloat { px(12) }
    static var buttonPad: CGFloat { px(18) }
    /// seconds a toast stays; one with an action stays longer, so there's time to reach it.
    static let toast = 3.0
    static let toastAction = 5.0
    /// `--switcher-on`: the switcher's selected view.
    static let switcherOn = RGBA.css(255, 255, 255, 0.20)
    static var switcherCellW: CGFloat { px(50) }
    static var switcherCellH: CGFloat { px(40) }
    static var switcherInset: CGFloat { px(4) }
    static var switcherH: CGFloat { switcherCellH + 2 * switcherInset }
    static var switcherSideGap: CGFloat { px(10) }
    static let onArtHover = RGBA.css(255, 255, 255, 0.12)
    static let onArtSelected = RGBA.css(255, 255, 255, 0.22)
    /// Where artwork or a row hasn't arrived yet over the player.
    static let onArtPlaceholder = RGBA.css(255, 255, 255, 0.08)
    /// What the player gradients darken toward: the expanded player's corners, the dock's bottom, and the fade under
    /// the dock's buttons.
    static let playerShadeStart = RGBA(hex: "081018")!
    static let playerShadeEnd = RGBA(hex: "060a14")!
    static let dockShade = RGBA(hex: "0a0e16")!
    static let dockHeadShade = RGBA(0, 0, 0, 0.34)
    /// How much of the tint stays where the dock and players darken toward a shade.
    static let playerShadeMix = 0.72
    /// The dark fill under window controls drawn over a cover (the large mini player).
    static let windowButtonOnArt = RGBA(0, 0, 0, 0.22)
    static let windowButtonOnArtHover = RGBA(0, 0, 0, 0.35)
    /// `--lyric-peek`, `--lyric-top-clear`: the previous line's room above the current one, as shares of the type size.
    static let lyricPeek: CGFloat = 1.0
    static let lyricTopClear = 0.1
    /// `--lyric-*` by distance d from the current line: opacity `max(min, near - d * step)`, blur `min(max, near + d * step)`.
    static let lyricDimNear = 0.46
    static let lyricDimStep = 0.07
    static let lyricDimMin = 0.14
    static let lyricHover = 0.9
    static let lyricBlurNear: CGFloat = 1.2
    static let lyricBlurStep: CGFloat = 0.9
    static let lyricBlurMax: CGFloat = 5.5
    /// `--lyric-glow`: two stacked glows round a held last word's letters, radii as shares of the line's height.
    static let lyricGlowTight: CGFloat = 0.025
    static let lyricGlowTightAlpha = 0.7
    static let lyricGlowWide: CGFloat = 0.05
    static let lyricGlowWideAlpha = 0.38
    struct LetterGlow: Sendable { let color: RGBA; let radius: CGFloat }
    static let lyricGlow = [LetterGlow(color: RGBA(1, 1, 1, lyricGlowTightAlpha), radius: lyricGlowTight),
                            LetterGlow(color: RGBA(1, 1, 1, lyricGlowWideAlpha), radius: lyricGlowWide)]
    /// `--lyric-fill-pace`: characters a second, never slower than the time to the next line allows.
    nonisolated static let lyricFillPace = 14.0
    /// `--lyric-hold-min`: seconds a pause or held last word needs to get the glow.
    nonisolated static let lyricHoldMin = 0.5
    /// `--lyric-glow-fade`, in seconds.
    nonisolated static let lyricGlowFade = 0.3
    static let lyricUnsung = RGBA.css(255, 255, 255, 0.58)
    /// `--lyric-move`, `--lyric-ease`, `--lyric-stagger`: seconds, and each lower line's delay after the one above.
    nonisolated static let lyricMove = 0.62
    /// `--lyric-move-lead`: seconds early, so the move has landed when the fill begins.
    nonisolated static let lyricMoveLead = lyricMove
    nonisolated static let lyricOverlapMin = lyricMove
    /// `--lyric-move-settle`: seconds the spring runs before it's at rest.
    nonisolated static let lyricMoveSettle = 1.4
    /// `--lyric-bounce`: how much a lyric line overshoots and settles when the lines move up.
    nonisolated static let lyricBounce = 0.35
    /// the shortest wait before a lyric line starts moving (one frame).
    nonisolated static let lyricMoveDelayMin = 1.0 / 120
    /// `--lyric-backing-scale`, `--lyric-backing-gap`: bracketed backing vocals on their own line under it.
    static let lyricBackingScale: CGFloat = 0.62
    static var lyricBackingGap: CGFloat { px(4) }
    static let lyricSecondScale: CGFloat = 0.62
    static let lyricSecondInk = 0.62
    static var lyricSecondGap: CGFloat { px(5) }
    /// `--lyric-gap-min`: seconds without lyrics that get the gap marker.
    nonisolated static let lyricGapMin = 5.0
    /// `--lyric-line-max`: the longest a line counts as sung, in seconds, when the server gives no end.
    nonisolated static let lyricLineMax = 6.0
    /// the gap marker's bars (`--lyric-gap-*`), sizes as shares of the type size.
    static let lyricGapBars = 4
    static let lyricGapWidth: CGFloat = 0.23
    static let lyricGapBarGap: CGFloat = 0.18
    static let lyricGapBarMin: CGFloat = 0.23
    static let lyricGapHeight: CGFloat = 1.14
    static let lyricGapBarStill = 0.5
    static let lyricGapUnlit = RGBA.css(255, 255, 255, 0.24)
    static let lyricGapGlow: CGFloat = 2.5
    static let lyricGapGlowRoom: CGFloat = 3
    /// `--lyric-gap-bounce-*`: bar i loops at `rate + i * spread` radians a second, offset by `i * phase`.
    static let lyricGapBounceRate = 2.1
    static let lyricGapBounceSpread = 0.37
    static let lyricGapBouncePhase = 1.9
    /// `--lyric-gap-swell`, `--lyric-gap-pop`: seconds the bars swell, then pop, ending `lyricGapPopLead` before the next line.
    static let lyricGapSwell = 0.65
    static let lyricGapPop = 0.14
    static let lyricGapPopLead = 0.05
    static let lyricGapSwellGrow = 0.35
    static let lyricGapSwellGlow = 0.6
    nonisolated static let lyricEase: (Double, Double, Double, Double) = (0.3, 1.18, 0.4, 1)
    nonisolated static let lyricStagger = 0.03
    /// how many lines below the current one the stagger reaches; lines further down move with the last of them.
    nonisolated static let lyricStaggerLines = 8
    /// while the window is dragged to a new size, how far the current lyric line may drift before the view follows it.
    static var lyricResizeDrift: CGFloat { px(24) }
    /// `--lyric-word-lift` (a share of the type size), `--lyric-word-lift-time`, `--lyric-word-lift-ease`, `--lyric-word-fall`.
    nonisolated static let lyricWordLift: CGFloat = 0.09
    nonisolated static let lyricWordLiftTime = 1.5
    /// `--lyric-word-lift-lead`: seconds a word starts rising before the fill reaches it.
    nonisolated static let lyricWordLiftLead = 0.3
    nonisolated static let lyricWordLiftEase: (Double, Double, Double, Double) = (0.25, 0.1, 0.25, 1)
    nonisolated static let lyricWordFall = 0.7
    /// `--lyric-lift-bounce`, `--lyric-lift-settle`: the dip below the line as a share of the lift, and its seconds.
    nonisolated static let lyricLiftBounce: CGFloat = 0.18
    nonisolated static let lyricLiftSettle = 0.32
    /// `--lyric-wave-*`: the held last word's rolling letters; height a share of the type size, phase a share of a cycle per
    /// letter, in and out in seconds.
    nonisolated static let lyricWaveHeight = 0.024
    nonisolated static let lyricWavePeriod = 0.643
    nonisolated static let lyricWavePhase = 0.16
    nonisolated static let lyricWaveIn = 0.25
    nonisolated static let lyricWaveOut = 0.45
    /// seconds before Core Animation layers take over a line's fill, once it has sharpened, so the swap can't be seen.
    nonisolated static let lyricLayerSettle = 0.36
    static let lyricRowSpread = 40
    nonisolated static let lyricRowSpreadStep = 0.02
    /// how many values a second the layers' animations are worked out at.
    nonisolated static let lyricLayerRate = 60.0
    /// the layers' clock is put right once it's this many seconds off the song's.
    nonisolated static let lyricLayerDrift = 0.03
    nonisolated static let lyricWordSoftEdge: CGFloat = 0.8
    /// the full screen player's right column (`--expanded-*`).
    static var expandedPanelTop: CGFloat { px(88) }
    static var expandedEdge: CGFloat { px(24) }
    /// `--lyric-expanded`: CSS `clamp(28px, 2.7vw, 44px)` of the window's CSS width.
    static let lyricExpandedShare: CGFloat = 0.027
    static let lyricExpandedMin: CGFloat = 28
    static let lyricExpandedMax: CGFloat = 44
    /// `--lyric-plain-scale`, `--lyric-plain`, `--lyric-plain-gap`: unsynced lyrics in the full screen player, as a share of `--lyric-expanded`, their ink and their line gap.
    static let lyricPlainScale: CGFloat = 1.0
    static let lyricPlain = 0.85
    static let lyricPlainGap: CGFloat = 18
    /// room beside the full-screen lyric column so the gap marker's glow and the line blur aren't cut.
    static let lyricBlurRoom: CGFloat = 72
    /// "Written By" after the lyrics (`--lyrics-credit-*`): its size and ink as shares of the lyrics'.
    static let lyricsCreditScale: CGFloat = 0.5
    static let lyricsCreditOpacity = 0.6
    /// `--cover-tall-ratio`: the full screen cover's height over its width with a tall loop video.
    static let coverTallRatio: CGFloat = 4 / 3
    /// how far the cover has grown, as a share, once the tall loop has fully taken over from the square one.
    static let coverFadeShare: CGFloat = 0.85
    /// a tall loop matching at less than this scale is cut from the square one, which then fills the growing cover.
    static let coverFitWhole: CGFloat = 0.9
    /// how far ahead of the loop it takes over from the other shape starts, in seconds.
    nonisolated static let coverJoinLead = 0.15
    /// `--cover-paused-scale`: the full screen cover while paused.
    static let coverPausedScale: CGFloat = 0.73
    nonisolated static let coverPause = 0.5
    /// `--player-meta-gap`, `--player-transport-gap`, `--player-volume-gap`: the player's title rows to the seek line,
    /// the seek line to the transport, and the transport to the volume row.
    static var playerMetaGap: CGFloat { px(16) }
    static var playerTransportGap: CGFloat { px(12) }
    static var playerVolumeGap: CGFloat { px(8) }
    /// `--marquee-*` (`MarqueeText`): speed in points a second, pause in seconds.
    static var marqueeSpeed: CGFloat { px(30) }
    static let marqueePause = 3.0
    static var marqueeFade: CGFloat { px(18) }
    static var marqueeGap: CGFloat { px(48) }
    /// a rolling line's leading fade: as wide as the gap, so the copy leaving is faded out by the time the next one rests.
    static var marqueeRollFade: CGFloat { marqueeGap }
    /// the truncated line under a running marquee: unseen, but not 0, so its links still take clicks.
    static let marqueeRestOpacity = 0.001
    /// `--sidebar-active-weight`: the current page's label in the sidebar.
    static let sidebarActiveWeight = strongWeight
    /// `--bar-scrub-rest`, `--bar-scrub-hover`: the bar's progress line at rest and under the pointer.
    static var barScrubRest: CGFloat { systemPt(2) }
    static var barScrubHover: CGFloat { px(5) }
    /// `--bar-scrub-rise`, `--bar-rows-blur`, `--bar-rows-dim`: the line's rise on hover and the title rows behind the times.
    static var barScrubRise: CGFloat { px(6) }
    static var barRowsBlur: CGFloat { px(5) }
    static let barRowsDim = 0.45
    /// `--bar-art-expand`: the glyph over the bar's artwork on hover; `--bar-scrub-reach` keeps the thin line easy to hit.
    static var barArtExpand: CGFloat { px(22) }
    static var barArt: CGFloat { systemPt(34) }
    static var barArtR: CGFloat { systemPt(5) }
    static var barArtTop: CGFloat { systemPt(10) }
    static var barArtLead: CGFloat { barPad + barInfoPad }
    /// `--bar-line-gap`: between the artwork and the progress line under it.
    static var barLineGap: CGFloat { systemPt(3.5) }
    /// `--bar-art-grow`: how much the bar's artwork grows under the pointer.
    static let barArtGrow: CGFloat = 1.08
    /// `--bar-scrub-delay`: how long the pointer rests on the bar's line before it rises and the times show.
    static let barScrubDelay = 0.35
    static var barScrubReach: CGFloat { px(8) }
    /// Soft copies of artwork: the dock's reflection, the hero wash, the page glow and the player's backdrop.
    static var reflectBlur: CGFloat { px(32) }
    /// soft copies are blurred once into a small image (`BlurredArtwork`): samples per blur radius kept, how much finer
    /// it's worked out, how many are kept, and how long a changing box waits before blurring again.
    nonisolated static let preBlurPitch: CGFloat = 6
    nonisolated static let preBlurWork = 4
    nonisolated static let preBlurKept = 12
    nonisolated static let preBlurSettle = 0.25
    /// The reflection's opacity and the soft copies' saturation.
    static let reflectOpacity = 0.52
    static let reflectSaturation = 1.2
    /// The hero wash behind Discover.
    static var heroGlowBlur: CGFloat { px(44) }
    /// the art under the hero wash and the player's glow fills a box this much larger than the space, centered.
    static let glowOversize: CGFloat = 1.4
    static let heroGlowSaturation = 1.3
    static let heroGlowOpacity = 0.6
    /// the Radio page's On Air card (`--station-*`): the station's picture, its padding and line gap, the live dot, and
    /// how far the picture's tint is darkened under the glow.
    static var stationHeroArt: CGFloat { px(186) }
    static var stationHeroPad: CGFloat { px(32) }
    static var stationHeroLineGap: CGFloat { px(6) }
    static var stationHeroTitle: CGFloat { displayText(32) }
    static var stationLiveDot: CGFloat { px(7) }
    static let stationOnAir = danger
    static let stationHeroShade = 0.55
    /// a group's heading in the station list: its icon and the room above and below it.
    static var stationGroupIcon: CGFloat { px(24) }
    static var stationGroupTop: CGFloat { px(18) }
    static var stationGroupBottom: CGFloat { px(6) }
    /// The page glow and the expanded player's glow. Brightness multiplies, as CSS `brightness()` does.
    static var pageGlowBlur: CGFloat { px(90) }
    static let pageGlowSaturation = 1.2
    static let pageGlowBrightness = 0.72
    static let pageGlowOpacity = 0.72
    static let pageGlowStep = 0.02
    nonisolated static let pageGlowCells = 8
    static var playerGlowBlur: CGFloat { px(110) }
    static let playerGlowSaturation = 1.3
    static let playerGlowBrightness = 0.82
    static let playerGlowOpacity = 0.55
    nonisolated static let duetInkL = 0.86
    nonisolated static let duetInkC = 0.14
    static let duetGlowTint = 0.35
    static let duetLight = 0.26
    static let duetLightMove = 0.9
    static let duetLightSpot = UnitPoint(x: 0.7, y: 0.35)
    static let duetLightReach = 0.55
    static let duetLightFar = 0.35
    static let duetLightDockShare = 0.5
    /// The bar glow's strength at its brightest (`--bar-glow-strength`).
    static let barGlowStrength = 0.36
    static var barGlowRise: CGFloat { px(125) }
    static var barGlowSide: CGFloat { px(160) }
    static var barGlowSpill: CGFloat { px(80) }
    static let barGlowFalloff = 1.5
    static let barGlowMaskStep: CGFloat = 4
    static var barUnderBlur: CGFloat { px(10) }
    /// `--bar-under-blur-under`: how far the strip reaches up behind the bar, to its middle, where its round ends are widest.
    static var barUnderBlurUnder: CGFloat { barR }
    static var barUnderBlurFade: CGFloat { px(8) }
    static var barUnderBlurH: CGFloat { barInset + barUnderBlurUnder }
    static let barGlowSpreadStart = 0.3
    static let barGlowSpread = 0.4
    static let barGlowDriftPeriod = 18.0
    static let barGlowDriftReach = 0.1
    static let barGlowDriftPhase = 2.1
    static let barGlowDriftRate: Float = 30
    static let barGlowDriftSteps = 72

    static let pageToneL = 0.32
    static let pageToneFloorL = 0.18
    static let pageToneStep = 0.01
    static let pageToneContrast = 4.5
    /// a page in a picture's own color keeps it, and its dim inks brighten to `pageToneContrast` over the page and to
    /// this over glass, at most to `pageInkBrightest`.
    static let pagePillContrast = 3.0
    static let pageInkBrightest = 0.96
    static let pageGlassLight = 0.12
    static let gamutFitMinC = 0.02
    static let gamutFitStep = 0.005
    static let pageToneChromaGain = 1.2
    static let pageToneChromaMax = 0.105
    static let pageLiftL = 0.045
    static let pageLiftC = 1.08
    static let pageGlassL = 0.1
    static let pageGlassTint = 0.38
    static let pageInkT3 = (l: 0.78, share: 0.7, cap: 0.05)
    static let pageInkT2 = (l: 0.86, share: 0.6, cap: 0.045)
    static let pageInkLine = (l: 0.86, share: 0.6, alpha: 0.13)
    static let pageInkRow = (l: 0.9, share: 0.5, alpha: 0.08)
    static let pageToneSolid = 0.28
    static let pageToneFade = 0.62
    static let pageToneFadeOpacity = 0.55
    static var pageToneReach: CGFloat { px(1100) }
    static let pageToneReachWindow = 1.25
    static var pageTintH: CGFloat { px(460) }
    static let pageTintTop = 0.56
    static let pageTintMid = 0.34
    static let pageTintMidAt = 0.62

    static let windowMaterial = NSVisualEffectView.Material.sidebar
    /// The page color over that blur: secondary text keeps 4:1 contrast even over pure white.
    static let windowTint = bg.opacity(0.74)
    /// The window server's blur radius behind the translucent window, in its own units.
    static let windowBlurRadius = 80

    /// A CSS box shadow: `blur` is the CSS blur length in tokens (SwiftUI's radius is half) and `y` the offset.
    /// SwiftUI has no spread, so negative spreads are left out.
    struct Shadow {
        var color: RGBA
        var blur: CGFloat
        var x: CGFloat = 0
        var y: CGFloat = 0
    }
    /// Floating panels, dialogs, the bar and the sidebar drawer.
    static let shadowFloat = Shadow(color: RGBA(0, 0, 0, 0.7), blur: 50, y: 18)
    /// The top bar's glass pills.
    static let shadowPill = Shadow(color: RGBA(0, 0, 0, 0.5), blur: 26, y: 8)
    /// A page's big cover.
    static let shadowArt = Shadow(color: RGBA(0, 0, 0, 0.7), blur: 48, y: 20)
    /// A row lifted by a drag, and the dock over the page.
    static let shadowLift = Shadow(color: RGBA(0, 0, 0, 0.45), blur: 30, y: 12)
    static let shadowDock = Shadow(color: RGBA(0, 0, 0, 0.31), blur: 22, x: -11)
    /// The expanded player's cover.
    static let shadowPlayerArt = Shadow(color: RGBA(0, 0, 0, 0.6), blur: 70, y: 30)
    /// The count badge on a multi-row drag.
    static let shadowBadge = Shadow(color: RGBA(0, 0, 0, 0.35), blur: 12, y: 4)
    static let shadowKnob = Shadow(color: RGBA(0, 0, 0, 0.4), blur: 4, y: 1)
    static let shadowKnobHue = Shadow(color: RGBA(0, 0, 0, 0.5), blur: 5, y: 1)
    static let shadowEqHandle = Shadow(color: RGBA(0, 0, 0, 0.45), blur: 8, y: 2)
    /// The play glyph over a thumbnail.
    static let hoverPlayShadow = Shadow(color: RGBA(0, 0, 0, 0.6), blur: 4, y: 1)

    /// Drag feedback: the empty slot where rows will land, and the lifted card with a second one peeking under it.
    /// The table's AppKit card lets a little of the rows show through.
    static let dragSlot = RGBA.css(255, 255, 255, 0.05)
    static let dragSlotEdge = RGBA.css(255, 255, 255, 0.07)
    static let dragCard = panel2.opacity(0.9)
    static let dragCardEdge = RGBA.css(255, 255, 255, 0.12)
    static let dragCardUnder = RGBA(hex: "34343a")!.opacity(0.86)
    static let dragCardUnderEdge = RGBA.css(255, 255, 255, 0.08)
    /// Songs dragged out of their list: the card that follows the pointer, how dim the rows left behind go, and the
    /// drop target's accent ring, `dropPad` past a target without its own box.
    static let dragOutCardW = px(280)
    /// The card's offset below and right of the pointer.
    static let dragOutOffsetX = px(14)
    static let dragOutOffsetY = px(12)
    static let dragOutDim = 0.4
    static let dragReadWait = 0.4
    static let rowUnavailableOpacity = 0.4
    static let dropPadCard = px(8)

    /// The EQ graph: grid lines, the 0 dB line, a handle's ring and the curve's area.
    static let eqGrid = RGBA.css(255, 255, 255, 0.09)
    static let eqGridBand = RGBA.css(255, 255, 255, 0.04)
    static let eqGridZero = RGBA.css(255, 255, 255, 0.26)
    static let eqHandleRing = RGBA(0, 0, 0, 0.25)
    static let eqAreaOpacity = 0.14
    /// Status boxes, problem fills and icons, and the thin ring round an invalid field or rule value.
    static let statusFill = RGBA.css(255, 255, 255, 0.06)
    static let dangerFill = danger.opacity(0.14)
    static let dangerInk = danger.mixed(with: RGBA(1, 1, 1), amount: 0.7)
    static let invalidRing = RGBA.css(255, 120, 120, 0.7)
    /// `--invalid-outline`'s width: a thin ring, so a value with a problem is marked quietly where it is.
    static let invalidRingW: CGFloat = 1
    static var statusPadY: CGFloat { px(11) }
    static var statusPadX: CGFloat { px(14) }
    static var statusGap: CGFloat { px(12) }
    /// A one-time question inside a panel (`PromptCard`): its padding and the gap between its parts.
    static var promptCardPad: CGFloat { px(16) }
    static var promptCardGap: CGFloat { px(10) }

    /// The brand: the dark app icon's gradient behind the sign-in screen, and the lockup of the mark and "navia" in
    /// Mona Sans 750 / width 125. Sizes are fractions of the mark's ink and match GPUI's `theme.rs`.
    static let brandTop = RGBA(hex: "3a3a40")!
    static let brandBottom = RGBA(hex: "0b0b0d")!
    static let brandWordWeight: CGFloat = 750
    static let brandWordWidth: CGFloat = 125
    static let brandWordTracking: CGFloat = -0.015
    nonisolated static let brandMarkStroke: CGFloat = 4.4
    static let brandWordRatio: CGFloat = 1.1
    static let brandGapRatio: CGFloat = 0.3

    /// The sign-in screen's form, card and lockup, and a labeled field's gaps.
    static var connectW: CGFloat { px(420) }
    static var connectGap: CGFloat { px(16) }
    static var connectHeadingGap: CGFloat { px(8) }
    static var connectCardPad: CGFloat { px(28) }
    static var connectMark: CGFloat { px(55) }
    static var fieldLabelGap: CGFloat { px(7) }
    static var fieldMessageGap: CGFloat { px(7) }
    static var fieldInset: CGFloat { px(3) }

    /// `--explicit-fill`, `--explicit-ink`: the explicit "E" mark.
    static let explicitFill = RGBA.css(255, 255, 255, 0.45)
    static let explicitInk = RGBA(0, 0, 0, 0.82)
    static let titleMarkRatio: CGFloat = 0.4
    static var titleMarkMin: CGFloat { displayText(13) }
    static let tintFallback = RGBA(hex: "34506b")!
    /// seconds between tries at reading artwork that isn't there yet: the first wait, doubling up to the longest.
    nonisolated static let artRetryFirst = 2.0
    nonisolated static let artRetryMax = 60.0

    /// Timing. Every hover change takes `hoverIn` going on and `hoverOut` going off, and a press `hoverPress`, all on
    /// the `hoverEase` cubic-bezier. The same values as GPUI.
    nonisolated static let hoverIn = 0.1
    nonisolated static let hoverOut = 0.24
    nonisolated static let hoverPress = 0.1
    nonisolated static let hoverEase: (Double, Double, Double, Double) = (0.2, 0.7, 0.2, 1)
    /// Controls an area's hover reveals stay this long after the pointer leaves, then fade over `hoverOut`.
    nonisolated static let revealGrace = 0.3
    nonisolated static let fast = 0.18
    nonisolated static let med = 0.34
    nonisolated static let dragSlide = 0.17
    nonisolated static let tintFade = 0.32
    /// `--banner-arrive`: a banner answering after the page is drawn: the photo header fades out, the banner header fades
    /// in and the page below moves down to it, on `easeOut`.
    nonisolated static let bannerArrive = 0.32
    nonisolated static let toggleFade = 0.2
    nonisolated static let playerEnter = 0.38
    nonisolated static let shelfScroll = 0.3
    nonisolated static let scrollRestoreWait = 2.0
    nonisolated static let panelSlide = 0.3
    /// seconds at most that a panel coming in waits, built off-screen, for the app to keep up with the display again.
    nonisolated static let panelBuildWait = 0.3
    /// a panel waiting to slide in: above 0, so it's drawn, and too faint to see.
    nonisolated static let panelWarmOpacity = 0.002
    nonisolated static let pressureReleaseGap = 10.0
    /// seconds after a release that freed pages are handed back again, once view and video teardown has finished.
    nonisolated static let releaseSettle = 1.0
    /// seconds the window's backdrops are swept after a page, panel, sheet, click or key, as new materials appear.
    nonisolated static let backdropSweepFor = 0.6
    /// `--art-fade`: artwork fading in as it arrives.
    nonisolated static let artFade = 0.18
    nonisolated static let pillSlide = 0.5
    nonisolated static let pillEase = lyricEase
    nonisolated static let pillStretch: CGFloat = 1.14
    nonisolated static let pillStretchY: CGFloat = 0.94
    nonisolated static let pillStretchPeak = 0.2
    nonisolated static let pillPress: CGFloat = 0.92
    nonisolated static let pillFade = fast
    /// `--song-fade`: the player's artwork and title cross-fading on a song change.
    nonisolated static let songFade = 0.25
    nonisolated static let viewFade = 0.26
    nonisolated static let switchDip: CGFloat = 0.96
    nonisolated static let switchDipIn = 0.09
    nonisolated static let switchDipBack = 0.24
    /// `--page-fade`, `--page-rise`: a new page fading in rising, or falling after Back.
    nonisolated static let pageFade = 0.15
    /// `--page-swap`: a page left from the sidebar fading out over the next one.
    nonisolated static let pageSwap = 0.12
    static var pageRise: CGFloat { px(6) }
    /// `--land-fade`, `--land-stagger`: a page's sections fading in as their content arrives, one after another; those
    /// past `landStaggerMax` share its delay.
    nonisolated static let landFade = 0.24
    nonisolated static let landStagger = 0.04
    nonisolated static let landStaggerMax = 4
    /// `--like-pop`, `--like-pop-scale`, `--like-pop-peak`: the heart growing and back as a song is liked, largest at that share of the time.
    nonisolated static let likePop = 0.3
    nonisolated static let likePopScale: CGFloat = 1.28
    nonisolated static let likePopPeak = 0.4
    nonisolated static let pillLeaveScale: CGFloat = 0.8
    /// `--row-flash`: rows lit as songs are queued or added to a playlist, fading back.
    nonisolated static let rowFlash = 0.35
    /// how long a list must hold still before the row under the pointer shows its buttons.
    static let rowHoverRest = 0.1
    /// every animation is nil (instant) while motion is reduced, so views never check the setting.
    nonisolated static func ease(_ duration: Double) -> Animation? { Motion.isReduced ? nil : .timingCurve(0.2, 0.7, 0.2, 1, duration: duration) }
    nonisolated static func easeOut(_ duration: Double) -> Animation? { Motion.isReduced ? nil : .easeOut(duration: duration) }
    nonisolated static func easeInOut(_ duration: Double) -> Animation? { Motion.isReduced ? nil : .easeInOut(duration: duration) }
    nonisolated static func hover(_ on: Bool) -> Animation? { hoverCurve(on ? hoverIn : hoverOut) }
    /// Controls an area's hover reveals: in like a hover, out after `revealGrace`.
    nonisolated static func reveal(_ on: Bool) -> Animation? { on ? hover(true) : hover(false)?.delay(revealGrace) }
    /// A press going down (`hoverPress`), or coming back up (`hoverIn`).
    nonisolated static func press(_ down: Bool) -> Animation? { hoverCurve(down ? hoverPress : hoverIn) }
    /// seconds per `PressPhase` step: `pressIn` going down, `pressOut` going up.
    nonisolated static let pressIn = 0.09
    nonisolated static let pressOut = 0.12
    nonisolated static let pressSwap = 0.1
    nonisolated static let menuHold = 0.4
    nonisolated static func activeFill(_ held: Bool) -> Animation? { easeOut(held ? activeFillGrow : activeFillFade) }
    nonisolated static func hoverCurve(_ duration: Double) -> Animation? {
        Motion.isReduced ? nil : .timingCurve(hoverEase.0, hoverEase.1, hoverEase.2, hoverEase.3, duration: duration)
    }
    /// A toggle's on state (shuffle, repeat, a switcher's segment, a view button) easing in and out, `toggleFade` both ways.
    nonisolated static var toggle: Animation? { hoverCurve(toggleFade) }
    nonisolated static let lyricWordLiftCurve = UnitCurve.bezier(startControlPoint: UnitPoint(x: lyricWordLiftEase.0, y: lyricWordLiftEase.1),
                                                                 endControlPoint: UnitPoint(x: lyricWordLiftEase.2, y: lyricWordLiftEase.3))
    /// the expanded player's cover settling to its playing or paused size, on the lyrics' rising-then-settling curve.
    nonisolated static var coverScale: Animation? {
        Motion.isReduced ? nil : .timingCurve(lyricEase.0, lyricEase.1, lyricEase.2, lyricEase.3, duration: coverPause)
    }
    /// AppKit's animations, eased out, or at once while motion is reduced.
    static func animate(_ duration: Double, _ changes: () -> Void) {
        NSAnimationContext.runAnimationGroup { context in
            context.duration = Motion.isReduced ? 0 : duration
            context.timingFunction = CAMediaTimingFunction(name: .easeOut)
            changes()
        }
    }
    /// AppKit's own animations, such as the table opening a gap under a drag: instant while motion is reduced.
    static func appKitMotion<R>(_ body: () -> R) -> R {
        guard Motion.isReduced else { return body() }
        NSAnimationContext.beginGrouping()
        NSAnimationContext.current.duration = 0
        NSAnimationContext.current.allowsImplicitAnimation = false
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer {
            CATransaction.commit()
            NSAnimationContext.endGrouping()
        }
        return body()
    }
    /// Whether a canceled table drag slides its card back to the rows.
    static var dragSlidesBack: Bool { !Motion.isReduced }

    static var textXS: CGFloat { textStyle(11) }
    static var textSM: CGFloat { textStyle(12) }
    static var textMD: CGFloat { textStyle(13) }
    static var textLG: CGFloat { textStyle(15) }
    static var textSection: CGFloat { textStyle(18) }
    static var textFeature: CGFloat { textStyle(17) }
    static var textSubtitle: CGFloat { displayText(23) }
    /// `--text-title`: album, playlist and mix titles, `--text-hero`: the artist's name.
    static var textTitle: CGFloat { textStyle(26) }
    static var textHero: CGFloat { textStyle(42) }
    /// `--body-weight`: plain text where a weight has to be named.
    static let bodyWeight = Font.Weight.regular
    /// `--emphasis-weight`: a line or word that stands out a little: names in short lists, counts, field labels, status lines.
    static let emphasisWeight = Font.Weight.medium
    /// `--strong-weight`: a line that stands out clearly without heading anything: a picked or current name, figures, the top result.
    static let strongWeight = Font.Weight.semibold
    /// `--label-weight`: small labels: kinds, uppercase labels, tags, badges, group headings in menus and lists, MORE.
    static let labelWeight = Font.Weight.semibold
    /// `--heading-weight`: headings of panels, dialogs, notices and empty states.
    static let headingWeight = Font.Weight.semibold
    static let sectionWeight = Font.Weight.semibold
    /// `--editor-section-weight`: the smart playlist editor's section headings, bolder than a page's.
    static let editorSectionWeight = Font.Weight.bold
    /// `--title-weight`: page, hero and sheet titles, names on station and mix tiles.
    static let titleWeight = Font.Weight.bold
    /// `--display-weight`: Roundup's big figures and year, the wordmark's fallback.
    static let displayWeight = Font.Weight.heavy
    static let buttonWeight = Font.Weight.medium
    static let primaryButtonWeight = Font.Weight.semibold
    /// `--service-button-weight`: a button in a connected service's colors.
    static let serviceButtonWeight = Font.Weight.semibold
    static let playerTitleWeight = Font.Weight.medium
    static let qualityWeight = Font.Weight.medium
    /// `--lyric-weight`: timed lyric lines and backing vocals, `--lyric-plain-weight`: untimed lyrics, `--lyric-second-weight`: a translation or pronunciation line.
    static let lyricWeight = Font.Weight.bold
    static let lyricPlainWeight = Font.Weight.semibold
    static let lyricSecondWeight = Font.Weight.semibold
    static let roundupTextWeight = Font.Weight.medium
    static let roundupLabelWeight = Font.Weight.bold
    /// `--symbol-weight`: a symbol at its plain stroke.
    static let symbolWeight = Font.Weight.regular
    /// `--glyph-weight`: small marks in controls: checks, crosses, plus, carets, disclosure chevrons, the explicit E.
    static let glyphWeight = Font.Weight.bold
    /// `--inline-glyph-weight`: symbols set in a line: row marks and actions, a menu button's caret, Back and Forward.
    static let inlineGlyphWeight = Font.Weight.semibold
    /// `--soft-glyph-weight`: a popup's up-down chevrons, the Downloads rows' buttons.
    static let softGlyphWeight = Font.Weight.medium
    static let rowTitleWeight = bodyWeight
    static var cardText: CGFloat { textSM }
    static let cardTitleWeight = bodyWeight
    static let settingsLabelWeight = bodyWeight
    static let albumArtistWeight = bodyWeight
    static var albumMetaText: CGFloat { textSM }
    static let albumMetaWeight = labelWeight
    static var tableHeadText: CGFloat { textSM }
    static let tableHeadWeight = labelWeight
    static var latestYearText: CGFloat { textXS }
    static let latestYearWeight = labelWeight
    static var latestTitleText: CGFloat { textLG }
    static let latestTitleWeight = bodyWeight
    static var latestCountText: CGFloat { textLG }
    static var badgeText: CGFloat { displayText(12) }
    static var qualityText: CGFloat { displayText(12) }
    static var qualityBarText: CGFloat { displayText(11.5) }
    static var modeBadgeText: CGFloat { displayText(9.5) }
    static var topResultName: CGFloat { displayText(24) }
    static var topResultArt: CGFloat { px(54) }
    static var topResultArtGap: CGFloat { px(14) }
    /// the top result card's top and leading padding.
    static var topResultInset: CGFloat { px(16) }
    static var topResultInsetEnd: CGFloat { px(24) }
    /// the top result card's bottom padding, the gap under its header and between its buttons.
    static var topResultSpace: CGFloat { px(12) }
    static let topResultSongs = 6
    static var songColumnGap: CGFloat { px(38) }

    static var rSM: CGFloat { px(8) }
    static var rMD: CGFloat { px(12) }
    /// a menu or popup row, and the find field at the top of a popup list.
    static var menuRowR: CGFloat { px(10) }
    static var popupFindH: CGFloat { px(34) }
    static var popupFindPadX: CGFloat { px(11) }
    /// a select's pill: its text inset, the room after the caret and the gap between them.
    static var selectPadLead: CGFloat { px(16) }
    static var selectPadTrail: CGFloat { px(12) }
    static var selectPillGap: CGFloat { px(6) }
    /// a select's list under its pill: taller rows than a menu's, the chosen one marked at its end in the accent. it
    /// flips above the pill when it fits better there, keeping at least `selectMinH`.
    static var selectGap: CGFloat { px(6) }
    static var selectMinW: CGFloat { px(240) }
    static var selectMinH: CGFloat { px(160) }
    static var selectRowH: CGFloat { px(34) }
    static var selectRowPadX: CGFloat { px(11) }
    static var selectCheckGap: CGFloat { px(10) }
    static var rRow: CGFloat { px(13) }
    static var rLG: CGFloat { px(22) }

    /// The page's side margin. A page inside the split view reads its gutter from `PageContext.gutter`.
    static var gutter: CGFloat { px(45) }
    /// The split view (Albums, Artists): the list, its rows and the page beside it. Below `splitMinW` (CSS width)
    /// only the page shows.
    static var splitListW: CGFloat { px(315) }
    static var splitListPad: CGFloat { px(20) }
    static var splitRowH: CGFloat { px(78) }
    static var splitRowPad: CGFloat { px(5) }
    static var splitArt: CGFloat { px(45) }
    static var splitRowGap: CGFloat { px(13) }
    static var splitRowInset: CGFloat { px(6) }
    static var splitLineFrom: CGFloat { px(60) }
    static var splitGlyph: CGFloat { px(26) }
    static var splitGutter: CGFloat { px(20) }
    static var splitEnd: CGFloat { px(25) }
    static let splitMinW: CGFloat = 760
    static let pageBreaks: [CGFloat] = [620, 720, 760, 780, 900, 1000]
    static var contentTop: CGFloat { px(32) }
    static let sidebarW: CGFloat = 245
    static let sidebarWMin: CGFloat = 200
    static let sidebarWMax: CGFloat = 360
    static var dockGrabW: CGFloat { px(12) }
    static let dockW: CGFloat = 437
    static let dockMinW: CGFloat = 340
    static let dockMaxW: CGFloat = 640
    /// What the page keeps beside a dragged dock: the room the default dock leaves at the narrowest docked window.
    static var pageMinW: CGFloat { px(478) }
    static var shelfFade: CGFloat { px(130) }
    static var shelfGap: CGFloat { px(4) }
    static let panelGap: CGFloat = 6
    static let windowMinW: CGFloat = 620
    static let windowMinH: CGFloat = 480
    static let windowControlsW: CGFloat = 101
    static let sidebarRowInset: CGFloat = 10
    static var barToolGap: CGFloat { px(10) }
    /// `--bar-w`: the bottom bar's widest, narrower pages keep `panelGap` at its sides.
    static var barW: CGFloat { px(1010) }
    static var barH: CGFloat { systemPt(54) }
    static var barR: CGFloat { barH / 2 }
    static var barInset: CGFloat { panelGap }
    /// `--bar-pad`: inside the bar's ends and between its three groups, `--bar-info-pad` around the artwork and title.
    static var barPad: CGFloat { systemPt(9) }
    static var barInfoPad: CGFloat { systemPt(8) }
    /// `--bar-transport-box`, `--bar-play-box`: previous, next, shuffle and repeat, and play, side by side with no gap.
    static var barTransportBox: CGFloat { systemPt(28) }
    static var barPlayBox: CGFloat { systemPt(36) }
    /// `--bar-skip`, `--bar-play`: the button sizes that draw a 14 pt skip and an 18 pt play glyph.
    static var barSkip: CGFloat { systemPt(17.5) }
    static var barPlay: CGFloat { systemPt(22.5) }
    /// `--bar-mode`: the shuffle and repeat size that draws an 11 pt glyph.
    static var barMode: CGFloat { systemPt(14) }
    /// `--bar-icon-box`, `--bar-icon`, `--bar-icon-gap`: the bar's other buttons and the space between them.
    static var barIconBox: CGFloat { systemPt(36) }
    static var barIcon: CGFloat { systemPt(15) }
    static var barIconGap: CGFloat { systemPt(1) }
    /// `--bar-group-gap`: between the right group's clusters, 9 pt with the icon gap on each side.
    static var barGroupGap: CGFloat { systemPt(7) }
    static let barTitleWeight = strongWeight
    /// The player chip over the bar, centered above the play controls.
    static var chipAboveMaxW: CGFloat { px(360) }
    static var chipAboveGap: CGFloat { px(10) }
    /// A code entry such as the AirPlay PIN: digit boxes, the gap between them, and the digit size.
    static var pinBoxW: CGFloat { px(54) }
    static var pinBoxH: CGFloat { px(62) }
    static var pinGap: CGFloat { px(10) }
    static var pinText: CGFloat { textSection }
    /// The AirPlay output badge: glyph to name, and the name's max width beside the bar's title.
    static var outputBadgeGap: CGFloat { px(6) }
    static var outputBadgeMaxW: CGFloat { px(200) }
    static let qualityGlyph: CGFloat = 0.905
    static let qualityGlyphTwinGap: CGFloat = 0.419
    static var topbarH: CGFloat { px(76) }
    static var pillH: CGFloat { px(56) }
    static var controlH: CGFloat { px(40) }
    static var scrollArrowW: CGFloat { px(34) }
    static var scrollArrowH: CGFloat { px(62) }
    static var scrollArrowGlyph: CGFloat { px(31) }
    static let scrollArrowWeight = Font.Weight.light
    static let scrollArrowMaterial: Material = .thinMaterial
    static let scrollArrowFill = RGBA.css(45, 46, 50, 0.55)
    static var iconW: CGFloat { px(38) }
    static var iconButtonH: CGFloat { px(34) }
    static var actionW: CGFloat { px(41) }
    static var songActionsPad: CGFloat { px(12) }
    /// a compact song row's length to its actions, with the row's gap.
    static var rowTimeGap: CGFloat { px(4) }
    /// song table number columns: Time and Plays, right-aligned with `numCellPad` after them; the song name ends with `nameCellPad`, other cells with `cellPad`.
    static var timeColW: CGFloat { px(78) }
    static var playsColW: CGFloat { px(76) }
    static var numCellPad: CGFloat { px(20) }
    static var cellPad: CGFloat { px(14) }
    static var nameCellPad: CGFloat { px(12) }
    /// `--popularity-col-w`, `--popularity-bar-w`, `--popularity-bar-gap`, `--popularity-bar-h`: the Heat meter, drawn on whole device pixels.
    static var popularityColW: CGFloat { px(64) }
    static var popularityBarW: CGFloat { px(2) }
    static var popularityBarGap: CGFloat { px(2) }
    static var popularityBarH: CGFloat { px(14) }
    /// `--popularity-on`, `--popularity-off` (`--t1` at 34%), `--popularity-heat-foot`, `--popularity-heat-top`; the playing row's lit bars are the accent's soft step.
    static var popularityOn: RGBA { t1 }
    static var popularityOff: RGBA { t1.opacity(t1.a * 0.34) }
    static var popularityHeatFoot: RGBA { t2 }
    static let popularityHeatTop = RGBA.css(255, 255, 255, 1)
    /// `--popularity-heat-sweep`, `--popularity-heat-sweep-step` (seconds): a light passes bar to bar once a period, rising over the first `heatFlashPeak` of it and gone by `heatFlashEnd`.
    static let popularityHeatSweep: Double = 4
    static let popularityHeatSweepStep: Double = 0.09
    static let heatFlashPeak: Double = 0.05
    static let heatFlashEnd: Double = 0.12
    nonisolated static let ease: (Double, Double, Double, Double) = (0.2, 0.7, 0.2, 1)
    static var thumb: CGFloat { px(42) }
    /// A list page (Downloads, Share Links): max width, gaps and row padding.
    static var listPageW: CGFloat { px(980) }
    static var listPageGap: CGFloat { px(30) }
    static var listRowPadX: CGFloat { px(10) }
    /// A list page's song or collection row.
    static var listRowH: CGFloat { px(68) }
    /// Share links: cover to title, the end-date and visits columns, and the button gap.
    static var shareSubjectGap: CGFloat { px(12) }
    static var shareEndsW: CGFloat { px(170) }
    static var shareVisitsW: CGFloat { px(170) }
    static var shareActionsGap: CGFloat { px(2) }
    static var cardW: CGFloat { px(200) }
    static var cardGap: CGFloat { px(32) }
    static var tileGap: CGFloat { px(20) }
    /// the narrowest card in a grid page; the cards stretch from it to fill the width (`gridFit`).
    static var gridCard: CGFloat { px(224) }
    static var gridRowGap: CGFloat { px(34) }
    static var heroArt: CGFloat { px(250) }
    /// The artist header: the photo at most `artistArtMaxRatio` as wide as tall, the gaps around the name, and the
    /// Top Songs and Latest Release columns under it.
    static let artistArtMaxRatio: CGFloat = 1.6
    static var artistHeadGap: CGFloat { px(32) }
    static var artistHeadTitleGap: CGFloat { px(16) }
    static var artistColumnsGap: CGFloat { px(44) }
    static var artistColumnsStackGap: CGFloat { px(24) }
    static let artistTopRows = 6
    static var sectionGap: CGFloat { px(42) }
    static var headMetaGap: CGFloat { px(14) }
    static var headActionsGap: CGFloat { sectionGap + px(6) }
    static var actionRowGap: CGFloat { px(8) }
    static var shelfHeadGap: CGFloat { px(16) }
    static var topRowGap: CGFloat { px(24) }
    static var nearViewMargin: CGFloat { 420 }
    /// The gap below a playlist's sort note. The table follows the note directly.
    static var orderNoteGap: CGFloat { px(28) }
    static var miniRowH: CGFloat { px(65) }
    /// room before a compact row's art, and between its art, text and actions.
    static var miniRowLead: CGFloat { px(5) }
    static var miniRowGap: CGFloat { px(12) }
    static var wideRowMinW: CGFloat { px(225) }
    static let wideRowRows = 3
    static var wideRowH: CGFloat { px(64) }
    static var wideRowGap: CGFloat { px(10) }
    static var wideRowPad: CGFloat { px(8) }
    static var wideRowThumb: CGFloat { px(48) }
    static var miniW: CGFloat { px(366) }
    static var miniH: CGFloat { px(100) }
    static var miniLarge: CGFloat { px(366) } // = miniW: the large one is a true square.
    static var miniR: CGFloat { rFloat }
    static var miniPad: CGFloat { px(12) }
    static var miniGap: CGFloat { px(12) }
    static var miniButton: CGFloat { px(34) }
    static var miniChromeButton: CGFloat { px(28) }
    static let miniGlass = 0.86
    static let miniScrimStart = 0.34
    static let miniScrimStrength = 0.92
    static var miniCornerMargin: CGFloat { px(16) }
    /// It resizes between the compact size and `miniMax` square, and stacks (cover behind, body over a scrim) once it's
    /// at least `miniStackH` tall and `miniStackRatio` of its width.
    static var miniMinW: CGFloat { miniW }
    static var miniMinH: CGFloat { miniH }
    static var miniMax: CGFloat { px(640) }
    static var miniStackH: CGFloat { px(220) }
    static let miniStackRatio: CGFloat = 0.6
    /// The band along each edge that resizes it. Corners take squares twice as big.
    static var miniGrip: CGFloat { px(8) }
    /// The island around the camera (`--island-*`). It is system chrome beside the camera, so its frame is in plain
    /// points, not the interface size. A camera gap narrower than `islandNotchMinW` is a hole in the menu bar, not a notch.
    static let islandNotchMinW: CGFloat = 100
    /// Concave corners where a hanging island meets the top edge, as the notch's.
    static let islandShoulder: CGFloat = 6
    static let islandRestCorner: CGFloat = 10
    static let islandOpenCorner: CGFloat = 26
    /// Each side of the camera at rest: the cover on the left, the level wave on the right.
    static let islandWing: CGFloat = 38
    static let islandRestArt: CGFloat = 22
    static let islandRestArtR: CGFloat = 6
    static let islandCapsuleH: CGFloat = 24
    static let islandCapsuleArt: CGFloat = 18
    static let islandCapsuleArtR: CGFloat = 5
    /// Used when the screen doesn't say how tall its menu bar is.
    static let islandMenuBarFallback: CGFloat = 30
    static let islandCapsuleMid: CGFloat = 10
    static let islandPeekW: CGFloat = 330
    static let islandPeekLineH: CGFloat = 30
    static let islandPeekSeconds = 3.2
    static let islandOpenW: CGFloat = 430
    static let islandOpenPad: CGFloat = 18
    static let islandOpenArt: CGFloat = 58
    static let islandOpenArtR: CGFloat = 10
    static let islandOpenGap: CGFloat = 12
    static let islandOpenTopGap: CGFloat = 12
    static let islandLyricH: CGFloat = 20
    static let islandTitleGap: CGFloat = 2
    static let islandPeekGap: CGFloat = 6
    static let islandProgressH: CGFloat = 18
    static let islandProgressGap: CGFloat = 8
    static let islandTimeW: CGFloat = 38
    static let islandLyricInk = 0.92
    static let islandLyricRise: CGFloat = 6
    static let islandGlowFade = 0.25
    static let islandWashFrom = 0.35
    static let islandMode: CGFloat = 18
    static let islandSkip: CGFloat = 20
    static let islandPlay: CGFloat = 28
    static let islandButton: CGFloat = 38
    static let islandTransportGap: CGFloat = 10
    static let islandWaveBars = 4
    static let islandWaveBarW: CGFloat = 2.5
    static let islandWaveGap: CGFloat = 2
    static let islandWaveH: CGFloat = 13
    static let islandWaveOpenH: CGFloat = 18
    static let islandWavePaused: CGFloat = 0.18
    /// Each wave's speed, its change and offset per bar, and its weight. Two per bar, so the bars never move in step.
    static let islandWaves: [(rate: Double, step: Double, phase: Double, weight: Double)] = [(5.1, 1.3, 1.7, 0.6), (8.3, -0.9, 0.6, 0.4)]
    static let islandWaveFloor = 0.28
    static let islandOpenDelay = 0.12
    static let islandCloseGrace = 0.45
    /// The pointer is read this often (seconds) while it is within `islandNearRoom` of the island, else at `islandPollFar`.
    static let islandPollNear = 1.0 / 60
    static let islandPollFar = 0.1
    static let islandNearRoom: CGFloat = 80
    /// How often (seconds) the windows are read for an app's own full screen, and the share of that the timer may drift.
    static let islandFullScreenEvery = 1.0
    static let islandFullScreenTolerance = 0.3
    static let islandFullScreenFade = 0.25
    /// Seconds after a display change before the screens are read again.
    static let islandScreensSettle = 0.3
    /// Mission Control: how often (seconds) the windows are read for an overview, faster while one is up or the island is
    /// faded, how often the frame probe may run, how many calm probes bring it back, and its fade.
    static let islandOverviewEvery = 0.25
    static let islandOverviewFast = 0.08
    static let islandOverviewProbe = 0.5
    static let islandOverviewDesktopReadings = 3
    static let islandOverviewFade = 0.14
    static let islandProbeSmall: CGFloat = 2
    static let islandProbeLarge: CGFloat = 40
    /// menu bar room: how often (seconds) the menus are measured, how long a measurement and one read in it may take
    /// before the island folds. status item slots are read at most every `islandStatusNear` while the pointer is on a
    /// menu bar, else every `islandStatusFar`, and the window list every `islandStatusWindows` while the pointer is on the wings.
    static let islandMenuEvery = 1.0
    static let islandMenuWait = 0.3
    static let islandMenuReadWait = 0.05
    static let islandStatusNear = 0.25
    static let islandStatusFar = 5.0
    static let islandStatusWindows = 0.5
    static let islandMenuTolerance = 0.2
    /// how close (points) under the menu bar counts as on it.
    static let islandMenuBarReach: CGFloat = 8
    /// seconds after the system says the Accessibility list changed before the permission reads back new.
    static let accessibilitySettle = 0.5
    static var islandSpring: Animation? { Motion.isReduced ? nil : .spring(response: 0.42, dampingFraction: 0.82) }
    static let islandFill = RGBA(0, 0, 0)
    static let islandGlowBlur: CGFloat = 16
    static let islandGlowRest = 0.45
    static let islandGlowOpen = 0.7
    static let islandGlowSpread: CGFloat = 3
    static let islandWashOpen = 0.55
    static let islandGlowRoom: CGFloat = 40
    /// The mini player's hairline seek bar, and a sync's progress bar and meter width. The sync track is the download
    /// ring's track.
    static var syncBarH: CGFloat { px(3) }
    static var syncMeterW: CGFloat { px(280) }
    static var syncTrack: RGBA { downloadTrack }
    /// With no total, a segment sweeps across the sync bar. A sync that isn't the first shows only after
    /// `syncShowAfter`.
    static let syncSweep: Double = 1.4
    static let syncSweepSpan: Double = 0.3
    static let syncShowAfter: Double = 10
    /// A station's line where a song's progress would be.
    static let liveLine = 0.3
    static var scrubThin: CGFloat { px(3) }
    static var scrubThinHover: CGFloat { px(5) }
    /// `--scrub-line`, `--scrub-line-hover`: the dock's and full screen's seek line, and how thick it gets under the pointer.
    static var scrubLine: CGFloat { px(4) }
    /// `--scrub-slot`: the height a seek line takes in layout, more than the line itself so it's easy to grab.
    static var scrubSlot: CGFloat { px(14) }
    static var scrubLineHover: CGFloat { px(7) }
    static var scrubChipEdge: CGFloat { px(46) }
    static var rXS: CGFloat { px(6) }
    /// How far a card or tile rises under the pointer.
    static var albumHeadGap: CGFloat { px(25) }
    static var albumInfoPadTop: CGFloat { px(20) }
    static var albumArtistGap: CGFloat { px(14) }
    static var albumMetaGap: CGFloat { px(12) }
    static var albumSectionGap: CGFloat { px(32) }
    static var albumFooterTop: CGFloat { px(20) }
    static var albumFooterLineGap: CGFloat { px(4) }
    /// `--countdown-*`; `countdownPadX` once it says "Out now".
    static var countdownR: CGFloat { rFloat }
    static var countdownGap: CGFloat { px(20) }
    static var countdownPadY: CGFloat { px(14) }
    static var countdownPadX: CGFloat { px(28) }
    static var countdownCellW: CGFloat { px(92) }
    static var countdownNumber: CGFloat { displayText(34) }
    static var countdownLabel: CGFloat { textXS }
    static var countdownLabelGap: CGFloat { px(4) }
    static let countdownFill = RGBA(0, 0, 0, 0.24)
    static let countdownDivider = glassDivider
    /// `--cover-label-inset`, `--cover-label-pad-y`, `--cover-label-pad-x`: the quiet "Mix" chip on a cover the app made.
    static var coverLabelInset: CGFloat { px(8) }
    static var coverLabelPadY: CGFloat { px(2) }
    static var coverLabelPadX: CGFloat { px(8) }
    /// `--cover-mark-*`: the bare label over a photo, as shares of the cover's width; tracking in em.
    static let coverMarkInset: CGFloat = 0.057
    static let coverMarkText: CGFloat = 0.052
    static let coverMarkGlyph: CGFloat = 0.076
    static let coverMarkGap: CGFloat = 0.029
    static let coverMarkTracking: CGFloat = 0.08
    /// `--art-glyph`: missing artwork's stand-in glyph, its point size as a share of the artwork.
    static let artGlyph: CGFloat = 0.406
    static let coverMarkInk = RGBA(1, 1, 1, 0.75)
    static let coverBrandLockup: CGFloat = 0.055
    static let coverBrandTop: CGFloat = 0.04
    static let coverBrandEnd: CGFloat = 0.045
    static let essentialsInk = RGBA(hex: "111111")!
    static let essentialsPaper = RGBA(hex: "c9c9c9")!
    /// `--card-text-gap`: from a card's art (or tile) to the text under it.
    static var cardTextGap: CGFloat { px(10) }
    /// most lines of the artist line under a mix or station tile.
    static let tileLines = 2
    /// Artist Radio tiles (`--station-*`), as shares of the tile's width. the shade runs from the tint mixed toward black
    /// (`stationShade`) at the bottom to clear at `stationShadeEnd` of the height; `scrim` behind the mark clears at
    /// `stationMarkShadeEnd`. `stationInset` is the photo's hover inset and corner radius.
    static let stationPad: CGFloat = 0.057
    static let stationName: CGFloat = 0.10
    static let stationNameBottom: CGFloat = 0.052
    static let stationFace: CGFloat = 0.133
    static let stationFaceGap: CGFloat = 0.019
    static let stationFacesBottom: CGFloat = 0.19
    static let stationInset: CGFloat = 0.029
    static let stationFaceHover: CGFloat = 1.12
    static let stationFaceSpread: CGFloat = 0.014
    static let stationShade: Double = 0.88
    static let stationShadeEnd: CGFloat = 0.55
    static let stationMarkShadeEnd: CGFloat = 0.34
    static let mixTilePad: CGFloat = stationPad
    static let mixWashContrast = 1.1
    static let mixWashTint = 0.25
    static let mixWashShadeEnd: CGFloat = 0.4
    static let mixFanSize: CGFloat = 0.40
    static let mixFanMid: CGFloat = 0.48
    static let mixFan = [FanCard(x: -0.125, y: 0.013, degrees: -12), FanCard(x: 0, y: 0, degrees: 0), FanCard(x: 0.125, y: 0.013, degrees: 12)]
    static let mixFanHover = [FanCard(x: -0.165, y: 0.023, degrees: -16), FanCard(x: 0, y: -0.02, degrees: 0), FanCard(x: 0.165, y: 0.023, degrees: 16)]
    static let mixFanSingle = FanCard(x: 0, y: 0, degrees: 0)
    static let vividBottomL = 0.56...0.64
    static let vividBoost = 4.0
    static let vividChroma = 0.05...0.22
    static let vividTopL = 0.55
    static let vividTopC = 0.5

    /// genre tiles (`--genre-tile-ratio`, `--genre-fan-*`): up to three covers fanned out of the bottom right.
    static let genreTileRatio: CGFloat = 4.0 / 3.0
    /// The name's inset as fractions of the tile's width.
    static let genreTilePadY: CGFloat = 0.07
    static let genreTilePadX: CGFloat = 0.08
    /// A cover's width as a fraction of the tile's, and how far the front cover's corner sits past the tile's edges.
    static let genreFanSize: CGFloat = 0.46
    static let genreFanRight: CGFloat = -0.05
    static let genreFanBottom: CGFloat = -0.17
    /// One fanned cover: its shift as a fraction of its own size, and its turn. Front to back.
    struct FanCard: Sendable { let x: CGFloat; let y: CGFloat; let degrees: Double }
    static let genreFan = [FanCard(x: 0, y: 0, degrees: 10), FanCard(x: -0.30, y: 0, degrees: -2), FanCard(x: -0.56, y: 0, degrees: -14)]
    static let genreFanHover = [FanCard(x: 0, y: -0.03, degrees: 13), FanCard(x: -0.34, y: -0.02, degrees: -3), FanCard(x: -0.64, y: 0, degrees: -18)]
    static let genreFanSingle = FanCard(x: 0, y: 0, degrees: 6)
    /// A tinted tile darkens toward the covers' corner: the lightness multiplier there and the ramp's angle in CSS degrees.
    static let tileFillShade = 0.7
    static let tileFillAngle = 150.0
    static let tileInkL = 0.86
    static let tileInkChroma = 0.11
    static let tileInkBoost = 1.6
    nonisolated static let tintTextSafeL = 0.47
    /// Dense genre rows: their minimum width, side padding, and cover-to-text gap.
    static var genreChipW: CGFloat { px(250) }
    static var genreRowPad: CGFloat { px(8) }
    static var genreRowGap: CGFloat { px(13) }

    static var rowH: CGFloat { pt(68).rounded() }
    static var rowCompactH: CGFloat { pt(38).rounded() }

    static var dockMinWindow: CGFloat { px(1180) }
    static var sidebarMinWindow: CGFloat { px(860) }
}

extension Font {
    static func navia(_ size: CGFloat, _ weight: Font.Weight = T.bodyWeight) -> Font { .system(size: size, weight: weight) }
}

extension Font.Weight {
    /// the same weight for AppKit text.
    var ns: NSFont.Weight {
        switch self {
        case .ultraLight: .ultraLight
        case .thin: .thin
        case .light: .light
        case .medium: .medium
        case .semibold: .semibold
        case .bold: .bold
        case .heavy: .heavy
        case .black: .black
        default: .regular
        }
    }
}

let accentPresets = ["5a93f5", "50ffff", "8b7cf6", "e879a6", "f2685c", "f5a33d", "4cc38a"]

/// colors the user can change at runtime (Settings > Accent color, saved as `accentHex`, or `accentSystem`).
@Observable final class Theme {
    static let defaultAccent = RGBA(hex: "5a93f5")!

    private(set) var accent: RGBA
    private(set) var followsSystem: Bool
    @ObservationIgnored private var chosen: RGBA
    @ObservationIgnored private var systemWatch: NSObjectProtocol?

    init() {
        chosen = UserDefaults.standard.string(forKey: "accentHex").flatMap(RGBA.init(hex:)) ?? Theme.defaultAccent
        followsSystem = UserDefaults.standard.bool(forKey: "accentSystem")
        accent = chosen
        refresh()
        systemWatch = NotificationCenter.default.addObserver(forName: NSColor.systemColorsDidChangeNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.refresh() }
        }
    }

    /// `#rrggbb`, lower case.
    var hex: String {
        String(format: "#%02x%02x%02x", Int((accent.r * 255).rounded()), Int((accent.g * 255).rounded()), Int((accent.b * 255).rounded()))
    }

    func setAccent(hex: String) {
        guard let color = RGBA(hex: hex) else { return }
        choose(color)
    }

    /// Matches GPUI's `hue_to_hex`: a fixed saturation and lightness, so any hue works on the dark page.
    func setAccent(hue: Double) {
        choose(RGBA.hsl(hue, T.accentS, T.accentL))
    }

    func followSystem() {
        followsSystem = true
        UserDefaults.standard.set(true, forKey: "accentSystem")
        refresh()
    }

    private func choose(_ color: RGBA) {
        chosen = color
        followsSystem = false
        UserDefaults.standard.set(false, forKey: "accentSystem")
        refresh()
        UserDefaults.standard.set(hex, forKey: "accentHex")
    }

    private func refresh() {
        let next = followsSystem ? Self.systemAccent() : chosen
        if next != accent { accent = next }
    }

    /// the system accent with its hue and chroma kept and its lightness held to the presets' range, so it reads on
    /// Navia's surfaces like they do, chroma drops only as far as sRGB needs. graphite and other grays give the default.
    static func systemAccent() -> RGBA {
        guard let system = NSColor.controlAccentColor.usingColorSpace(.sRGB) else { return defaultAccent }
        let color = RGBA(system.redComponent, system.greenComponent, system.blueComponent)
        let high = max(color.r, color.g, color.b), low = min(color.r, color.g, color.b), l = (high + low) / 2
        let saturation = high == low ? 0 : (high - low) / (1 - abs(2 * l - 1))
        guard saturation >= T.systemAccentMinS else { return defaultAccent }
        let lightness = accentPresets.compactMap(RGBA.init(hex:)).map { OKLCH.from($0).l }
        let o = OKLCH.from(color)
        let held = min(max(o.l, lightness.min() ?? o.l), lightness.max() ?? o.l)
        var chroma = o.c
        if !OKLCH.inSRGB(l: held, c: chroma, h: o.h) {
            var (fits, over) = (0.0, chroma)
            for _ in 0..<24 {
                let mid = (fits + over) / 2
                if OKLCH.inSRGB(l: held, c: mid, h: o.h) { fits = mid } else { over = mid }
            }
            chroma = fits
        }
        return OKLCH.rgb(l: held, c: chroma, h: o.h)
    }

    /// the accent's hsl hue, in degrees.
    var hue: Double {
        let (r, g, b) = (accent.r, accent.g, accent.b)
        let high = max(r, g, b), d = high - min(r, g, b)
        guard d > 0 else { return 0 }
        let h = high == r ? (g - b) / d : high == g ? (b - r) / d + 2 : (r - g) / d + 4
        return (h * 60 + 360).truncatingRemainder(dividingBy: 360)
    }

    /// `--row-selected`: a selected song row, the accent at 30%.
    var rowSelected: RGBA { Self.rowSelected(accent) }
    static func rowSelected(_ accent: RGBA) -> RGBA { accent.opacity(0.30) }
    /// `--row-flash-fill`: the accent at 24%.
    var rowFlashFill: RGBA { Self.rowFlashFill(accent) }
    static func rowFlashFill(_ accent: RGBA) -> RGBA { accent.opacity(0.24) }

    /// A downloaded collection's mark and a filling download ring.
    var downloaded: RGBA { accent }
    /// A sync's bar.
    var syncFill: RGBA { accent }
    var downloadedInk: RGBA { onAccent }

    var dropTarget: RGBA { accent.mixed(with: RGBA(1, 1, 1), amount: 0.5).opacity(0.16) }

    /// The current song's title.
    var accentSoft: RGBA { accent.mixed(with: RGBA(1, 1, 1), amount: 0.55) }
    /// `--link-ink`: a web address inside running text.
    var linkInk: RGBA { accentSoft }

    /// White or dark ink, whichever has the larger APCA contrast on the accent.
    var onAccent: RGBA {
        let dark = RGBA(hex: "0b1220")!, white = RGBA(1, 1, 1)
        return abs(white.apcaLc(on: accent)) > abs(dark.apcaLc(on: accent)) ? white : dark
    }
}

extension EnvironmentValues {
    /// True while drawing an offscreen check image, where AppKit-backed views can't render.
    @Entry var isSnapshot = false
    @Entry var onSystemMaterial = false
    @Entry var chromeInactive = false
    /// false while the main window isn't shown: its motion lands at once instead of animating unseen.
    @Entry var motionLive = true
    /// the full screen player or the roundup covers the page, so its videos hold still.
    @Entry var pageCovered = false
    /// The user's colors, for shared views that aren't handed the shell (the sync meter under an empty state).
    @Entry var theme: Theme? = nil
    @Entry var pageToneReach = PageToneReach.fade
    nonisolated var pageTone: PageTone? {
        get { self[PageToneKey.self] }
        set { self[PageToneKey.self] = newValue }
    }
    var pageInk: PageInk { pageTone?.ink ?? .neutral }
}

nonisolated private struct PageToneKey: EnvironmentKey {
    static let defaultValue: PageTone? = nil
}

nonisolated private struct ControlHoverInkKey: EnvironmentKey {
    static let defaultValue: Color? = nil
}

extension EnvironmentValues {
    /// set by `HoverBrighten` while hovered, so `ControlInk` inside it brightens too.
    nonisolated var controlHoverInk: Color? {
        get { self[ControlHoverInkKey.self] }
        set { self[ControlHoverInkKey.self] = newValue }
    }
}

/// controls' ink: the page ink on a toned page, else the system's.
nonisolated struct ControlInk: ShapeStyle {
    func resolve(in environment: EnvironmentValues) -> some ShapeStyle {
        if let hover = environment.controlHoverInk { return AnyShapeStyle(hover) }
        return environment.pageTone.map { AnyShapeStyle($0.ink.t2.color) } ?? AnyShapeStyle(.foreground)
    }
}

extension ShapeStyle where Self == ControlInk {
    static var controlInk: ControlInk { ControlInk() }
}

/// Reduce Motion. Follows the system's Accessibility setting live, and the animation tokens in `T` read it.
/// Check runs can force it with `-naviaReduceMotion YES|NO`.
@Observable final class Motion {
    static let shared = Motion()
    private(set) var reduced = false
    /// The same flag, readable from the animation tokens, which aren't on the main actor.
    nonisolated private static let flag = Atomic<Bool>(false)
    nonisolated static var isReduced: Bool { flag.load(ordering: .relaxed) }
    @ObservationIgnored private var forced: Bool?
    @ObservationIgnored private var observer: NSObjectProtocol?

    private init() {
        if UserDefaults.standard.object(forKey: "naviaReduceMotion") != nil { forced = UserDefaults.standard.bool(forKey: "naviaReduceMotion") }
        observer = NSWorkspace.shared.notificationCenter.addObserver(forName: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification,
                                                                      object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { Motion.shared.update() }
        }
        update()
    }

    /// Check runs: force reduced motion on or off, or nil to follow the system again.
    func force(_ value: Bool?) {
        forced = value
        update()
    }

    private func update() {
        let on = forced ?? NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        Self.flag.store(on, ordering: .relaxed)
        if reduced != on { reduced = on }
    }
}

@Observable final class LowPower {
    static let shared = LowPower()
    private(set) var on = false
    @ObservationIgnored private var forced: Bool?
    @ObservationIgnored private var observer: NSObjectProtocol?

    private init() {
        #if DEBUG
        if UserDefaults.standard.object(forKey: "naviaLowPower") != nil { forced = UserDefaults.standard.bool(forKey: "naviaLowPower") }
        #endif
        // posted on whichever thread changed the power state.
        observer = NotificationCenter.default.addObserver(forName: .NSProcessInfoPowerStateDidChange, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { LowPower.shared.update() }
        }
        update()
    }

    func force(_ value: Bool?) {
        forced = value
        update()
    }

    private func update() {
        let value = forced ?? ProcessInfo.processInfo.isLowPowerModeEnabled
        if on != value { on = value }
    }
}

/// the system's thermal pressure, read from `kOSThermalNotificationPressureLevelName`, which moves sooner than
/// `ProcessInfo.thermalState`. `hot` from Heavy up, and for `heatHold` after it drops, so motion art doesn't flicker.
@Observable final class Heat {
    static let shared = Heat()
    private(set) var hot = false
    /// the system's own level, nil until read.
    @ObservationIgnored private(set) var level: UInt64?
    @ObservationIgnored private var forced: UInt64?
    @ObservationIgnored private var token: Int32 = 0
    @ObservationIgnored private var cooling: Task<Void, Never>?

    private init() {
        #if DEBUG
        if UserDefaults.standard.object(forKey: "naviaThermal") != nil { forced = UInt64(max(0, UserDefaults.standard.integer(forKey: "naviaThermal"))) }
        #endif
        guard let name = kOSThermalNotificationPressureLevelName,
              notify_register_dispatch(name, &token, .main, { token in MainActor.assumeIsolated { Heat.shared.read(token) } }) == NOTIFY_STATUS_OK
        else { update(); return }
        read(token)
    }

    private static let heavy = UInt64(kOSThermalPressureLevelHeavy.rawValue)

    /// check runs: a level to stand in for the system's, or nil to follow it again.
    func force(_ value: UInt64?) {
        forced = value
        update()
    }

    private func read(_ token: Int32) {
        var state: UInt64 = 0
        guard notify_get_state(token, &state) == NOTIFY_STATUS_OK else { return }
        if state != level { Log.app.info("thermal pressure level \(state)") }
        level = state
        update()
    }

    private func update() {
        if (forced ?? level ?? 0) >= Self.heavy {
            cooling?.cancel()
            cooling = nil
            set(true)
        } else if hot, cooling == nil {
            cooling = Task {
                try? await Task.sleep(for: .seconds(T.heatHold))
                guard !Task.isCancelled else { return }
                cooling = nil
                set(false)
            }
        }
    }

    private func set(_ value: Bool) {
        guard hot != value else { return }
        withAnimation(T.ease(T.motionReveal)) { hot = value }
    }
}

enum PressPhase {
    case rest, held, squash, over

    var scale: CGFloat {
        switch self {
        case .rest: 1
        case .held: T.pressHold
        case .squash: T.pressSquash
        case .over: T.pressOver
        }
    }

    var motion: Animation {
        switch self {
        case .held, .squash: .easeOut(duration: T.pressIn)
        case .over, .rest: .easeInOut(duration: T.pressOut)
        }
    }
}

// MARK: the Roundup (`--roundup-*`, `--flow-*`, `--grain-*` in the mockup)

extension T {
    static let flowBaseL = 0.60
    static let flowBlobL: [Double] = [0.68, 0.55, 0.64, 0.50]
    static let flowChroma = 0.21
    static let flowHueSteps: [Double] = [0, -35, 30, 0]
    static let flowMuddy = 70.0...135.0
    static let flowBlob: (long: CGFloat, short: CGFloat) = (1.3, 0.9)
    static let flowStops: [Double] = [0.8, 0.6, 0.36, 0.14, 0]
    static let flowStopAt: [Double] = [0, 0.25, 0.55, 0.8, 1]
    static let flowShade = 0.38
    static let flowShadeReach: CGFloat = 0.5
    static var pickPhoto: CGFloat { px(132) }
    static var pickGap: CGFloat { px(22) }
    static var pickCardPad: CGFloat { px(26) }
    static var pickHeadMin: CGFloat { px(360) }
    static var pickRing: CGFloat { px(3.5) }
    static var pickRingGap: CGFloat { px(3) }
    static var pickCheck: CGFloat { px(30) }
    static var pickCheckGlyph: CGFloat { px(13.5) }
    static let pickCheckInset: CGFloat = 0.04
    static let pickCheckFrom: CGFloat = 0.4
    nonisolated static var pickSpring: Animation? { Motion.isReduced ? nil : .spring(duration: 0.3, bounce: 0.35) }
    static let pickPage = 24
    static let pickOfferMax = 240
    static let pickSuggest = 3
    static var roundupBannerH: CGFloat { px(230) }
    static var roundupBannerPadX: CGFloat { px(40) }
    static var roundupBannerTitle: CGFloat { displayText(54) }
    static var roundupBannerTitleW: CGFloat { px(600) }
    static var roundupBannerYear: CGFloat { displayText(170) }
    static var roundupBannerYearPad: CGFloat { px(36) }
    static var roundupBannerYearGap: CGFloat { px(32) }
    static var roundupBannerYearMinW: CGFloat { px(220) }
    static var roundupBannerGap: CGFloat { px(8) }
    static var roundupBannerButtonGap: CGFloat { px(10) }
    static let roundupBannerYearFade = 0.15
    static let roundupBannerYearAlpha = 0.55
    static let roundupBannerYearDot: CGFloat = 0.76
    static let roundupBannerRegion: Float = 1
    static let roundupBannerScanDepth: Float = 0.72
    static let roundupBannerQuiet = SIMD4<Float>(0, 0.1, 0.6, 0.9)
    static let roundupBannerScrim: [(alpha: Double, at: Double)] = [(0.7, 0), (0.35, 0.45), (0, 0.75)]
    static var roundupSlide: CGSize { CGSize(width: slide(1400), height: slide(875)) }
    static func slide(_ v: CGFloat) -> CGFloat { v * zoom }
    static func slideText(_ v: CGFloat) -> CGFloat { displayText(v) }
    static var roundupMaxW: CGFloat { slide(760) }
    static var roundupRow: CGFloat { px(72) }
    static var roundupNumber: CGFloat { slideText(190) }
    static var roundupHero: CGFloat { slideText(104) }
    static var roundupName: CGFloat { slideText(120) }
    static var roundupHead: CGFloat { slideText(64) }
    static var roundupRank: CGFloat { slideText(44) }
    static var roundupRankLead: CGFloat { slideText(46) }
    static var roundupStat: CGFloat { slideText(46) }
    static var roundupRowName: CGFloat { slideText(40) }
    static var roundupLeadLine: CGFloat { slideText(36) }
    static var roundupSmallName: CGFloat { slideText(28) }
    static var roundupGenreTitle: CGFloat { slideText(84) }
    static var roundupNumberLabel: CGFloat { slideText(48) }
    static var roundupMark: CGFloat { slide(56) }
    static let roundupGenreBars: CGFloat = 1.6
    static let roundupRule = 0.3
    static var roundupLabel: CGFloat { textStyle(11) }
    static let roundupLabelTracking: CGFloat = 0.6
    static var roundupWide: CGFloat { slide(1100) }
    static var roundupColumn: CGFloat { slide(540) }
    static var roundupListName: CGFloat { slide(440) }
    static var roundupGap: CGFloat { slide(70) }
    static var roundupLead: CGFloat { displayText(30) }
    static var roundupFact: CGFloat { displayText(24) }
    static var roundupArt: CGFloat { slide(400) }
    static var roundupFanArt: CGFloat { slide(300) }
    static var roundupFaceArt: CGFloat { slide(150) }
    static var roundupPlayArt: CGFloat { slide(170) }
    static var roundupDayArt: CGFloat { slide(120) }
    static var roundupMonthArt: CGSize { CGSize(width: slide(232), height: slide(120)) }
    static var roundupBarH: CGFloat { 3 }
    static var roundupBarGap: CGFloat { px(6) }
    static var roundupHeadGap: CGFloat { px(14) }
    static var roundupTitleRoom: CGFloat { windowControlsW + px(60) }
    static var roundupToolLead: CGFloat { px(4) }
    static var roundupToolGap: CGFloat { px(6) }
    static var roundupToolPad: CGFloat { px(12) }
    static var roundupToolCaret: CGFloat { px(9) }
    static var roundupToolPopPad: CGFloat { px(14) }
    static var roundupToolPopGap: CGFloat { px(10) }
    static var roundupButtonH: CGFloat { px(50) }
    static var roundupButtonPad: CGFloat { px(30) }
    static var roundupBottom: CGFloat { px(34) }
    static let roundupEvery = 9.0
    static var roundupRise: CGFloat { slide(26) }
    static let roundupReveal = 0.6
    static let roundupRevealReduced = 0.4
    static let roundupArriveScale: CGFloat = 0.94
    static var roundupArriveRise: CGFloat { slide(18) }
    static let roundupArrive = 0.8
    static let roundupTeaserIn = 0.2
    static let roundupTeaserOut = 1.9
    static let roundupResult = 2.3
    static let roundupStep = 0.6
    static let roundupRankFirst = 1.0
    static let roundupRankGap = 0.55
    static let roundupRankOpen = 0.5
    static let roundupRankLand = 1.0
    static let roundupCount = 1.2
    static let roundupCountLong = 2.4
    static let roundupMonthFirst = 0.9
    static let roundupMonthGap = 0.28
    static let roundupBuildEnd = 7.0
    static let roundupBeat = 0.35
    static let roundupFade = 0.45
    static let roundupTransition = 1.2
    static let roundupTransitionReduced = 0.35
    static let roundupBuildAfter = 0.85
    static let roundupFlyFlash: Float = 0.06
    static let roundupFlyGrow: CGFloat = 0.25
    static let roundupColorShift = 1.5
    static let roundupHues: [Double] = [295, 245, 0, 160, 215, 215, 27, 300, 335, 27, 265, 160, 0, 160, 230, 245]
    static let roundupLandedHue = 230.0
    static let roundupFieldBase = RGBA(hex: "121214")!
    static let roundupRing: [(l: Double, c: Double, step: Double)] = [(0.86, 0.09, 0), (0.66, 0.17, 0), (0.58, 0.19, -30), (0.72, 0.15, 28)]
    static let roundupFieldDown: Float = 4
    static let roundupDotPitch: Float = 3
    static let roundupScanDepth: Float = 0.36
    static let roundupStars: Float = 1.3
    static let roundupFieldRate = 60
    static let roundupFieldStill: Float = 40
    static let roundupSlideExportScale: CGFloat = 2
    static let roundupQuiet = SIMD4<Float>(0.14, 0.2, 0.86, 0.82)
    static let roundupQuietTitle = SIMD4<Float>(0.14, 0.36, 0.86, 0.7)
    static let roundupInkChroma = 0.14
    static let roundupInkFrom = 0.78
    static let roundupInkContrast = 3.0
    static let roundupUnderText = 0.45
    static let roundupBodyInk = (l: 0.9, c: 0.035, contrast: 6.0)
    static let roundupDimInk = (l: 0.78, c: 0.05, contrast: 4.5)
    static let roundupPictureChroma = 0.035
    static let roundupPictureHueGap = 25.0
    static let roundupTracking: CGFloat = -0.02
    static let roundupLineGap: CGFloat = 0.12
    static let roundupGlow: [(radius: CGFloat, strength: Double)] = [(3, 0.8), (8, 0.35)]
    static let roundupGlowWarm = 1.0
    static let roundupGlowFade = 0.8
    static let roundupSnippetAt = 0.3
    static let roundupSnippetFade = 0.8
    static let roundupIssOrbit = 92.7
    static let roundupHugeTracking: CGFloat = -0.04
    static let roundupFitMin: CGFloat = 0.3
    static let roundupRunnersUp = 4
    static var roundupLapsArt: CGFloat { slide(340) }
    static let roundupLapsGlobe: CGFloat = 0.56
    static let roundupLapsStation: CGFloat = 0.17
    static let roundupLapsStationAt = CGPoint(x: 0.44, y: -0.28)
    static var roundupSummaryBelow: CGFloat { px(120) }
    static var roundupYearTile: CGFloat { displayText(64) }
    static let roundupFaceEdge: CGFloat = 64
    static let roundupFaceHeroTop: CGFloat = 90
    static let roundupFaceHeroH: CGFloat = 620
    static let roundupFaceArtR: CGFloat = 26
    static let roundupFaceLabel: CGFloat = 23
    static let roundupFaceRow: CGFloat = 28
    static let roundupFaceStat: CGFloat = 66
    static let roundupFaceFoot: CGFloat = 26
    static let roundupFaceMark: CGFloat = 30
    static let roundupFaceLight = RGBA(0.975, 0.97, 0.98)
    static let roundupFaceInk = RGBA(0.07, 0.07, 0.09)
    static let roundupFaceDark = RGBA(hex: "121214")!
    static let roundupColorK = 5
    static let roundupColorSide = 40
    static let roundupColorL: [Double] = [0.32, 0.42, 0.27, 0.38, 0.23]
    static let roundupColorChroma = 0.07...0.2
    static let roundupColorBoost = 1.4
    static let roundupWarmHue = 62.0
    static let roundupPosterPaper = RGBA(0.925, 0.918, 0.898)
    static let roundupPosterNight = RGBA(hex: "151517")!
    static let roundupPosterEdge: CGFloat = 52
    static let roundupPosterTitle: CGFloat = 112
    static let roundupPosterRow: CGFloat = 30
    static let roundupPosterSmall: CGFloat = 23
    static let roundupPosterMark: CGFloat = 22
    static let roundupExportPoints = CGSize(width: 810, height: 1440)
    static let roundupExportScale: CGFloat = 1080 / 810
    static var roundupExportMark: CGFloat { px(26) }
    static var roundupExportEdge: CGFloat { px(56) }
    static let roundupArtShadow = Shadow(color: RGBA(0, 0, 0, 0.35), blur: 60, y: 16)
    static let roundupLightShadow = Shadow(color: RGBA(0, 0, 0, 0.18), blur: 36, y: 10)
}

// MARK: Apple art

extension T {
    /// the artist banner's art: across the page from the window's top, this tall per width, filled from its center.
    static let appleBannerAspect: CGFloat = 1 / 2
    /// the banner's header, where its title and buttons sit, grows by this share of the page width over `HeadBase`.
    static let appleBannerHeadShare: CGFloat = 11 / 32
    static var appleBannerHeadBase: CGFloat { systemPt(219) }
    /// Apple's art fades evenly into the color under it from `FadeFrom` to `FadeTo` of its height, its last row
    /// stretched down past its foot to there. nothing darkens it.
    static let appleBannerFadeFrom = 0.5
    static let appleBannerFadeTo = 1.3
    /// the blur at its foot, from none at `From` to full at `Full`, shares of its height.
    static var appleBannerFootBlur: CGFloat { px(36) }
    static let appleBannerFootBlurFrom = 0.8
    static let appleBannerFootBlurFull = 1.15
    /// how many stacked blurs it's made of.
    static let appleBannerFootBlurSteps = 2
    static var appleBannerContentBottom: CGFloat { px(40) }
    static var appleLogoMaxW: CGFloat { px(420) }
    static var appleLogoMaxH: CGFloat { px(120) }
    /// the logo keeps its own color only with this contrast over the banner's lower part and the page.
    static let appleLogoContrastMin = 3.0
    static let appleLogoSampleFrom = 0.55
    /// art drawn as a band inside black bars shows whole at the banner's width, only its band seen, the band's foot
    /// reaching this share of the title's height into the title.
    static let appleBandTitleReach: CGFloat = 0.22
    /// black bars: edge rows and columns with this share of their pixels at or under `appleBarInk` (0-255), at least
    /// `appleBarLeast` of the picture on some side, read at `appleBarSample` pixels a side.
    nonisolated static let appleBarInk: UInt8 = 8
    nonisolated static let appleBarShare = 0.98
    nonisolated static let appleBarLeast: CGFloat = 0.05
    nonisolated static let appleBarSample = 384
    /// the banner moves at this share of the scroll.
    static let appleBannerParallax: CGFloat = 0.5
    /// the banner blurs and fades into the page color while these shares of its art's height scroll by.
    static let appleCollapseFrom: CGFloat = 0.28
    static let appleCollapseTo: CGFloat = 0.6
    static var appleCollapseBlur: CGFloat { px(40) }
    /// art is asked for at sizes rounded up to this many pixels, so a resize asks again only now and then.
    nonisolated static let appleArtSizeStep: CGFloat = 64
    /// Apple's art is decoded this much over the pixels it fills on screen, never under.
    static let appleDecodeSlack: CGFloat = 1.02
    /// how many of Home's artists keep their banners and top songs ready.
    static let artistPrefetchHome = 8
    /// seconds Home rests before its prefetch, and the pointer rests on an artist card before its own.
    nonisolated static let homePrefetchWait = 1.5
    nonisolated static let hoverPrefetchWait = 0.15
    /// `--banner-wait`, `--search-prefetch-wait`: an artist page nothing is known of waits this long for Apple's answer
    /// before it draws without it, and search results are looked up once typing has stopped this long.
    nonisolated static let bannerWait = 0.4
    nonisolated static let searchPrefetchWait = 0.3
    /// a motion video fading in over its picture, or out over its still.
    nonisolated static let motionReveal = 0.6
    /// how far ahead of the picture on screen a new size of a motion video opens, in seconds.
    nonisolated static let motionSwapLead = 0.4
    /// how often a new size that isn't ready yet is looked at, in seconds.
    nonisolated static let motionSwapPoll = 0.05
    /// how long a video's view that came in outside the window, with a page or player sliding in, looks whether it's inside.
    nonisolated static let motionEntrance = 2.0
    nonisolated static let motionSwapLimit = 2.0
    /// art on screen is asked for at a new size once the size has held this long, in seconds.
    nonisolated static let appleArtSettle = 0.3
    /// seconds motion art stays still after the thermal pressure drops below heavy.
    static let heatHold = 30.0
    /// the side player's cover holds this long after the video is ready, then the video dissolves in over it.
    nonisolated static let motionHandoffWait = 1.4
    nonisolated static let motionHandoffFade = 1.2
    /// the side player's video: shade from top to bottom, faded out from `motionFadeFrom` down.
    static let motionShadeTop = 0.0
    static let motionShade = 0.0
    static let motionFadeFrom = 0.75
    /// the opacity of something faded out that stays in place, since SwiftUI drops a backdrop at 0 and rebuilds it each time.
    static let hiddenKeep = 0.001
    /// the soft scroll edge under the top bar (`ScrollEdge`, `SCROLL_EDGE_*`): the page's backdrop over the content at
    /// this opacity at the top, fading to none `scrollEdgeReach` below the bar. it shows once content is this far under.
    static let scrollEdgeOpacity = 0.85
    static let scrollEdgeReach: CGFloat = 10
    static let scrollEdgeStart: CGFloat = 0.5
    /// the capture is taken at half resolution, as the system's is.
    static let scrollEdgeScale = 0.5
    /// a slight blur of what's right under the bar, fading out by `scrollEdgeBlurReach` below the window's top.
    static let scrollEdgeBlur: CGFloat = 3
    static let scrollEdgeBlurReach: CGFloat = 24
}
