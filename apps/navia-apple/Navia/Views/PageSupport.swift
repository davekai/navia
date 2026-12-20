import QuartzCore
import SwiftUI

@Observable final class PageWidths: Equatable, @unchecked Sendable {
    var page: CGFloat = 0
    var layout: CGFloat = 0

    func set(page: CGFloat, layout: CGFloat) {
        if self.page != page { self.page = page }
        if self.layout != layout { self.layout = layout }
    }

    static func == (a: PageWidths, b: PageWidths) -> Bool { a === b }
}

struct PageContext: Equatable {
    var dockUnder: CGFloat = 0
    /// how far the side player is in, 0 to 1, as it slides.
    var dockShown: CGFloat = 0
    /// where the side player is going, 0 or 1, for layouts that change once rather than through the slide.
    var dockTarget: CGFloat = 0
    var hasBar = false
    var controlsLead: CGFloat = 0
    var widths = PageWidths()
    var widthLess: CGFloat = 0
    var cssStep: CGFloat = .infinity
    var windowHeight: CGFloat = 0
    /// when the page was opened, so sections arriving after its entrance fade in (`LandSection`).
    var pageSince = Date.distantPast
    /// The page's side margin: `T.gutter`, or `T.splitGutter` for the page beside the split list.
    var gutter: CGFloat = T.gutter
    var end: CGFloat = 0

    var pageWidth: CGFloat { max(0, widths.page - widthLess) }
    var layoutWidth: CGFloat { widths.layout > 0 ? max(0, widths.layout - widthLess) : 0 }
    var cssWidth: CGFloat { pageWidth / T.scale }
    var tableLeading: CGFloat { gutter - T.gutter }
    var tableTrailing: CGFloat { gutter - T.gutter + end + dockUnder }
    var shelfFade: CGFloat { T.shelfFade * dockShown }
    var settledShelfFade: CGFloat { T.shelfFade * dockTarget }
    var shelfGap: CGFloat { T.shelfGap * dockShown }
    var gridWidth: CGFloat { layoutWidth > 0 ? layoutWidth : pageWidth }
    var searchWidth: CGFloat { T.px(self[atMost: 620] ? 120 : self[atMost: 1000] ? 168 : 187) }
    subscript(atMost css: CGFloat) -> Bool {
        assert(T.pageBreaks.contains(css), "not a page break: \(css)")
        return cssStep <= css
    }

    static func step(css: CGFloat) -> CGFloat { T.pageBreaks.first { css <= $0 } ?? .infinity }
}

extension EnvironmentValues {
    @Entry var pageContext = PageContext()
    @Entry var inPageScroll = false
}

enum PagePadding {
    static func bottom(hasBar: Bool) -> CGFloat { T.px(48) + (hasBar ? T.barH + T.barInset + T.px(24) : 0) }
    static var top: CGFloat { T.topbarH + T.contentTop }
    static var rowTop: CGFloat { T.topbarH + T.chipGap }
}

struct PageScroll<Row: View, Content: View>: View {
    /// an artist's photo, whose colors fill the page.
    var photo: URL? = nil
    /// Nil for a page under the top bar. A value places the page below other content, clipped at its top.
    var top: CGFloat? = nil
    var keep = "page"
    /// the page starts at the window's top, over this banner.
    var banner: ArtistBanner? = nil
    /// follows how far the page has scrolled, as an artist page's banner does.
    var scroll: BannerScroll? = nil
    @ViewBuilder var row: Row
    @ViewBuilder var content: Content
    @Environment(\.pageContext.pageSince) private var pageSince
    @Environment(\.pageContext.hasBar) private var hasBar
    @Environment(\.pageContext.dockUnder) private var dockUnder
    @Environment(\.isSnapshot) private var isSnapshot

    var body: some View {
        // padding, not a content inset: NSScrollView keeps its inset for itself, so content under the top bar took no clicks.
        // a plain stack: a lazy one re-estimates the page height while scrolling and drops frames, the shelves are lazy.
        let inner = Group(subviews: row) { rows in
            VStack(alignment: .leading, spacing: 0) {
                if !rows.isEmpty {
                    VStack(alignment: .leading, spacing: 0) { rows }.padding(.bottom, T.filterRowGap)
                }
                VStack(alignment: .leading, spacing: T.sectionGap) {
                    Group(subviews: content) { sections in
                        ForEach(Array(sections.enumerated()), id: \.element.id) { index, section in
                            // each section moves as one when the page above it changes height, so its rows keep together.
                            section.modifier(LandSection(index: index, pageSince: pageSince)).geometryGroup()
                        }
                    }
                }
            }
            .padding(.top, top ?? (banner != nil ? 0 : rows.isEmpty ? PagePadding.top : PagePadding.rowTop))
        }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.bottom, PagePadding.bottom(hasBar: hasBar))
            .padding(.trailing, dockUnder)
            .environment(\.inPageScroll, true)
            .background(alignment: .top) {
                if let banner { PageBackdrop(top: .banner(banner)) } else if let photo { PageBackdrop(top: .photo(photo)) } else if top == nil { ScrollEdgeCapture() }
            }
        if isSnapshot {
            inner.frame(maxHeight: .infinity, alignment: .top).clipped()
        } else if top != nil {
            ScrollView(.vertical) { inner }
                .scrollIndicators(.never)
                .scrollEdgeEffectHidden(true, for: .top)
                .keepsScroll(keep)
                .clipped()
        } else {
            ScrollView(.vertical) { inner }
                .scrollIndicators(.never)
                .scrollEdgeEffectHidden(true, for: .top)
                .keepsScroll(keep)
                .modifier(BannerScrolling(banner: banner?.scroll ?? scroll))
        }
    }
}

extension PageScroll where Row == EmptyView {
    init(photo: URL? = nil, top: CGFloat? = nil, keep: String = "page", banner: ArtistBanner? = nil, scroll: BannerScroll? = nil, @ViewBuilder content: () -> Content) {
        self.init(photo: photo, top: top, keep: keep, banner: banner, scroll: scroll, row: { EmptyView() }, content: content)
    }
}

struct PageTint: View {
    let base: RGBA

    init(hex: String) { base = RGBA(hex: hex) ?? T.tintFallback }
    init(color: RGBA) { base = color }

    var body: some View {
        LinearGradient(stops: [.init(color: base.opacity(T.pageTintTop).color, location: 0),
                               .init(color: base.opacity(T.pageTintMid).color, location: T.pageTintMidAt),
                               .init(color: .clear, location: 1)], startPoint: .top, endPoint: .bottom)
            .frame(height: T.pageTintH)
            .frame(maxWidth: .infinity)
            .allowsHitTesting(false)
    }
}

/// a blur that fades out toward its edge, or over a band. it drops the material's tint so flat pages stay flat.
/// SwiftUI's materials are window-server backdrops in a translucent window and can lag the content by a frame,
/// so this uses AppKit's effect with the backdrop kept in the app. `.active` keeps it the same when unfocused.
struct EdgeBlurView: NSViewRepresentable {
    var edge: VerticalEdge = .top
    var radius: CGFloat?
    var fade: CGFloat = 0
    /// round top corners: then the top and both ends fade over `fade`, following the corners, and the bottom stays solid.
    var corner: CGFloat = 0
    /// shares of the height, top down: none above the first, full from the second. replaces the edge's fade.
    var band: (from: Double, full: Double)? = nil

    func makeNSView(context: Context) -> EdgeBlurNSView { EdgeBlurNSView(edge: edge, radius: radius, fade: fade, corner: corner, band: band) }
    func updateNSView(_ nsView: EdgeBlurNSView, context: Context) { nsView.radius = radius }
}

final class EdgeBlurNSView: NSView {
    private let effect = InAppEffectView()
    private let fade = CAGradientLayer()
    private let shaped = CALayer()
    private let edge: VerticalEdge
    private let fadeIn: CGFloat
    private let corner: CGFloat
    private let band: (from: Double, full: Double)?
    var radius: CGFloat? { didSet { if radius != oldValue { effect.blurRadius = radius } } }

    init(edge: VerticalEdge, radius: CGFloat?, fade fadeIn: CGFloat, corner: CGFloat, band: (from: Double, full: Double)? = nil) {
        self.edge = edge
        self.fadeIn = fadeIn
        self.corner = corner
        self.band = band
        self.radius = radius
        super.init(frame: .zero)
        wantsLayer = true
        effect.blendingMode = .withinWindow
        effect.material = .fullScreenUI
        effect.state = .active
        effect.blurRadius = radius
        effect.blurOnly = true
        addSubview(effect)
        // layer y runs up in this view, so the gradient's start is the top.
        fade.colors = edge == .top
            ? [NSColor.black.cgColor, NSColor.black.cgColor, NSColor.clear.cgColor]
            : [NSColor.clear.cgColor, NSColor.black.cgColor, NSColor.black.cgColor]
        fade.locations = [0, 0, 1]
        if let band {
            fade.colors = [NSColor.clear.cgColor, NSColor.clear.cgColor, NSColor.black.cgColor, NSColor.black.cgColor]
            fade.locations = [0, NSNumber(value: band.from), NSNumber(value: band.full), 1]
        }
        fade.startPoint = CGPoint(x: 0.5, y: 1)
        fade.endPoint = CGPoint(x: 0.5, y: 0)
        // the shaped mask is the shadow of the shape inset by half the fade: a gaussian about a quarter of the fade wide
        // runs from clear at the edge to full a fade in.
        shaped.shadowColor = NSColor.black.cgColor
        shaped.shadowOpacity = 1
        shaped.shadowOffset = .zero
        shaped.shadowRadius = fadeIn / 2
        layer?.mask = corner > 0 ? shaped : fade
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func layout() {
        super.layout()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        effect.frame = bounds
        fade.frame = bounds
        shaped.frame = bounds
        if corner > 0 {
            let half = fadeIn / 2
            // y runs up here: the top is max y, and the shape runs a fade past the bottom so it stays solid there.
            let body = CGRect(x: half, y: -fadeIn, width: max(0, bounds.width - fadeIn), height: max(0, bounds.height + half))
            let r = max(0, min(corner - half, body.width / 2))
            let path = CGMutablePath()
            path.move(to: CGPoint(x: body.minX, y: body.minY))
            path.addLine(to: CGPoint(x: body.minX, y: body.maxY - r))
            path.addArc(tangent1End: CGPoint(x: body.minX, y: body.maxY), tangent2End: CGPoint(x: body.minX + r, y: body.maxY), radius: r)
            path.addLine(to: CGPoint(x: body.maxX - r, y: body.maxY))
            path.addArc(tangent1End: CGPoint(x: body.maxX, y: body.maxY), tangent2End: CGPoint(x: body.maxX, y: body.maxY - r), radius: r)
            path.addLine(to: CGPoint(x: body.maxX, y: body.minY))
            path.closeSubpath()
            shaped.shadowPath = path
        }
        if band == nil, edge == .bottom, bounds.height > 0 {
            fade.locations = [0, NSNumber(value: min(1, fadeIn / bounds.height)), 1]
        }
        CATransaction.commit()
    }
}

/// AppKit's within-window effect with its backdrop rendered in the app instead of by the window server.
/// `InAppBackdrops` sets this only where the layer has the key, so other macOS versions keep AppKit's behavior.
/// It's applied again after AppKit's own updates, which may rebuild the layers.
final class InAppEffectView: NSVisualEffectView {
    /// Keeps only the backdrop's blur, dropping its color filters and tint layers.
    var blurOnly = false { didSet { renderInApp() } }
    var blurRadius: CGFloat? { didSet { renderInApp() } }

    override func viewDidMoveToWindow() { super.viewDidMoveToWindow(); renderInApp() }
    override func layout() { super.layout(); renderInApp() }
    override func updateLayer() { super.updateLayer(); renderInApp() }
    override func viewDidChangeEffectiveAppearance() { super.viewDidChangeEffectiveAppearance(); renderInApp() }

    private func renderInApp() {
        guard let root = layer else { return }
        let blurOnly = blurOnly
        /// Whether this layer is or holds a backdrop. With `blurOnly`, every other layer is hidden.
        @discardableResult func walk(_ layer: CALayer) -> Bool {
            var holdsBackdrop = false
            if InAppBackdrops.isBackdrop(layer) {
                holdsBackdrop = true
                InAppBackdrops.keepInApp(layer)
                if blurOnly, let filters = layer.filters, filters.contains(where: { !Self.isBlur($0) }) {
                    layer.filters = filters.filter(Self.isBlur)
                }
                if let blurRadius, let filters = layer.filters,
                   filters.contains(where: { Self.isBlur($0) && (($0 as AnyObject).value(forKey: "inputRadius") as? NSNumber)?.doubleValue != Double(blurRadius) }) {
                    // a drawn backdrop keeps the radius its filter first had, so a changed radius takes a new filter.
                    layer.filters = filters.map { filter in
                        guard Self.isBlur(filter), let fresh = (filter as? NSObject)?.copy() as? NSObject else { return filter }
                        fresh.setValue(blurRadius, forKey: "inputRadius")
                        return fresh
                    }
                }
            }
            for sub in layer.sublayers ?? [] where walk(sub) { holdsBackdrop = true }
            if blurOnly, !holdsBackdrop, layer !== root, !layer.isHidden { layer.isHidden = true }
            return holdsBackdrop
        }
        walk(root)
    }

    private static func isBlur(_ filter: Any) -> Bool {
        let object = filter as AnyObject
        let type = (object.responds(to: NSSelectorFromString("type")) ? object.value(forKey: "type") as? String : nil) ?? ""
        let name = (object.responds(to: NSSelectorFromString("name")) ? object.value(forKey: "name") as? String : nil) ?? ""
        return type.localizedCaseInsensitiveContains("blur") || name.localizedCaseInsensitiveContains("blur")
    }
}

/// the system's soft scroll edge, drawn as the system draws it: the page's backdrop is captured where it's drawn, under the
/// content, and replayed over the content under the top bar, from `scrollEdgeOpacity` at the top to nothing at
/// `topbarH + scrollEdgeReach`. it shows only once content has scrolled under the bar. one per scroll view.
@MainActor final class ScrollEdge: NSObject {
    private static var key = 0
    private weak var scroll: NSScrollView?
    private let group: String
    private let capture: CALayer
    private let replay = ScrollEdgeReplayView()
    /// where the capture sits, the page's backdrop before a bare fallback.
    private var hosts: [(view: WeakView, page: Bool)] = []
    private var shown = false

    static var height: CGFloat { T.topbarH + T.scrollEdgeReach }

    /// the edge of `scroll`, made on first use.
    static func of(_ scroll: NSScrollView) -> ScrollEdge {
        if let edge = objc_getAssociatedObject(scroll, &key) as? ScrollEdge { return edge }
        let edge = ScrollEdge(scroll)
        objc_setAssociatedObject(scroll, &key, edge, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
        return edge
    }

    private init(_ scroll: NSScrollView) {
        self.scroll = scroll
        group = "navia.scrollEdge.\(UInt(bitPattern: ObjectIdentifier(scroll).hashValue))"
        capture = InAppBackdrops.layer(group: group, captureOnly: true, scale: T.scrollEdgeScale)
        super.init()
        replay.group = group
        replay.autoresizingMask = [.width, scroll.isFlipped ? .maxYMargin : .minYMargin]
        replay.isHidden = true
        scroll.addSubview(replay, positioned: .above, relativeTo: nil)
        scroll.contentView.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(self, selector: #selector(moved), name: NSView.boundsDidChangeNotification, object: scroll.contentView)
        capture.isHidden = true
    }

    /// `page`: the host draws the page's backdrop, so the capture goes there over a bare host.
    func attach(_ host: NSView, page: Bool) {
        hosts.removeAll { $0.view.view == nil || $0.view.view === host }
        hosts.append((WeakView(host), page))
        place()
    }

    func detach(_ host: NSView) {
        hosts.removeAll { $0.view.view == nil || $0.view.view === host }
        place()
    }

    @objc private func moved() { place() }

    /// puts the capture at the visible top of the scroll view, in the best host, and shows the edge once scrolled.
    func place() {
        guard let scroll else { return }
        let clip = scroll.contentView
        let under = clip.bounds.minY + scroll.contentInsets.top > T.scrollEdgeStart
        // from the scroll view's own top, which can sit a point above its clip view's.
        let b = scroll.bounds
        let band = NSRect(x: b.minX, y: scroll.isFlipped ? b.minY : b.maxY - Self.height, width: b.width, height: Self.height)
        if replay.frame != band { replay.frame = band }
        let host = (hosts.last { $0.page && $0.view.view?.window != nil } ?? hosts.last { $0.view.view?.window != nil })?.view.view
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        if let host, let layer = host.layer {
            if capture.superlayer !== layer { layer.addSublayer(capture) }
            capture.frame = host.convert(band, from: scroll)
        } else {
            capture.removeFromSuperlayer()
        }
        let show = under && host != nil
        capture.isHidden = !show
        CATransaction.commit()
        if replay.isHidden == show { replay.isHidden = !show }
        if show != shown {
            shown = show
            #if DEBUG
            ScrollEdgeLog.record(show)
            #endif
        }
    }
}

private struct WeakView {
    weak var view: NSView?
    init(_ view: NSView) { self.view = view }
}

/// the edge's replay, over the scroll view's content and under the top bar, over a slight blur of what's right under
/// the bar. the capture already holds the window's behind-window blur, so nothing else is drawn.
final class ScrollEdgeReplayView: NSView {
    var group = "" {
        didSet {
            blur = InAppBackdrops.layer(group: group + ".blur", captureOnly: false, scale: T.scrollEdgeScale)
            backdrop = InAppBackdrops.layer(group: group, captureOnly: false, scale: T.scrollEdgeScale)
        }
    }
    private var blur: CALayer? {
        didSet {
            oldValue?.removeFromSuperlayer()
            guard let blur, let filter = InAppBackdrops.blurFilter() else { return }
            filter.setValue(T.scrollEdgeBlur, forKey: "inputRadius")
            blur.filters = [filter]
            blur.mask = blurFade
            layer?.insertSublayer(blur, at: 0)
            needsLayout = true
        }
    }
    private let blurFade = CAGradientLayer()
    private var backdrop: CALayer? {
        didSet {
            oldValue?.removeFromSuperlayer()
            guard let backdrop else { return }
            backdrop.mask = fade
            layer?.addSublayer(backdrop)
            needsLayout = true
        }
    }
    private let fade = CAGradientLayer()

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        fade.colors = [NSColor.black.withAlphaComponent(T.scrollEdgeOpacity).cgColor, NSColor.black.withAlphaComponent(0).cgColor]
        blurFade.colors = [NSColor.black.cgColor, NSColor.clear.cgColor]
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func layout() {
        super.layout()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        backdrop?.frame = bounds
        fade.frame = bounds
        let reach = CGRect(x: 0, y: 0, width: bounds.width, height: min(bounds.height, T.scrollEdgeBlurReach))
        blur?.frame = reach
        blurFade.frame = CGRect(origin: .zero, size: reach.size)
        CATransaction.commit()
    }
}

/// where a scroll view's edge captures the page: drawn last in the page's backdrop, or behind content that has none.
struct ScrollEdgeCapture: NSViewRepresentable {
    var page = false
    func makeNSView(context: Context) -> ScrollEdgeCaptureView { ScrollEdgeCaptureView(page: page) }
    func updateNSView(_ nsView: ScrollEdgeCaptureView, context: Context) {}
}

final class ScrollEdgeCaptureView: NSView {
    let page: Bool
    private weak var edge: ScrollEdge?

    init(page: Bool) {
        self.page = page
        super.init(frame: .zero)
        wantsLayer = true
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        edge?.detach(self)
        edge = nil
        guard window != nil, let scroll = enclosingScrollView else { return }
        let found = ScrollEdge.of(scroll)
        edge = found
        found.attach(self, page: page)
    }

    override func setFrameOrigin(_ newOrigin: NSPoint) {
        super.setFrameOrigin(newOrigin)
        edge?.place()
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        edge?.place()
    }
}

#if DEBUG
/// every time a scroll edge shows or hides, for CoreCheck's `edgeLog`.
@MainActor enum ScrollEdgeLog {
    static var entries: [(CFTimeInterval, Double)] = []
    static func record(_ shown: Bool) {
        entries.append((CACurrentMediaTime(), shown ? 1 : 0))
        if entries.count > 4000 { entries.removeFirst(1000) }
    }
}
#endif

/// tells an artist banner how far its page has scrolled. one structure whatever the page.
private struct BannerScrolling: ViewModifier {
    let banner: BannerScroll?

    func body(content: Content) -> some View {
        content.onScrollGeometryChange(for: CGFloat.self, of: { $0.contentOffset.y + $0.contentInsets.top }) { _, moved in banner?.scrolled(to: moved) }
    }
}

/// A section heading that can open a page.
struct SectionTitle: View {
    let title: String
    var action: (() -> Void)? = nil
    @Environment(\.pageInk) private var ink

    var body: some View {
        if let action {
            Button(action: action) {
                HStack(spacing: T.px(6)) {
                    label
                    Image(systemName: "chevron.right").font(.system(size: T.sectionChevronGlyph, weight: T.glyphWeight)).foregroundStyle(ink.t2.color)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        } else {
            label
        }
    }

    private var label: some View {
        Text(title).font(.navia(T.textSection, T.sectionWeight)).tracking(-0.012 * T.textSection)
    }
}

struct Shelf<Content: View>: View {
    let title: String
    var action: (() -> Void)? = nil
    var tiles = false
    var note: String? = nil
    /// A small glass button at the heading's right, such as "See Discography".
    var more: ShelfMore? = nil
    var head = true
    @ViewBuilder var content: Content
    @Environment(\.pageContext.gutter) private var gutter
    @Environment(\.pageContext.shelfFade) private var fade
    @Environment(\.pageContext.shelfGap) private var gap
    @State private var hovering = false

    var body: some View {
        VStack(alignment: .leading, spacing: T.shelfHeadGap) {
            if head { ShelfHead(title: title, note: note, action: action, more: more) }
            HScrollRow(leading: gutter, trailing: gutter + fade, spacing: tiles ? T.tileGap : T.cardGap,
                       arrowLeading: T.px(10), trailingFade: fade, trailingGap: gap, shelfHover: hovering) { content }
        }
        .modifier(ShelfHover(hovering: $hovering))
    }
}

struct PagedShelf<Cell: View>: View {
    let title: String
    var note: String? = nil
    let count: Int
    @ViewBuilder let cell: (Int) -> Cell
    @Environment(\.pageContext) private var ctx
    @State private var hovering = false

    var body: some View {
        let (gutter, fade, gap) = (ctx.gutter, ctx.shelfFade, ctx.shelfGap)
        // laid out for where the side player is going, so the tiles reflow once, not with every step of its slide.
        let width = ctx.gridWidth - 2 * gutter - ctx.settledShelfFade
        let (columns, fit) = gridFit(width: width, cell: T.wideRowMinW, gap: T.tileGap)
        let cellW = max(0, fit)
        let per = columns * T.wideRowRows
        let height = CGFloat(T.wideRowRows) * T.wideRowH + CGFloat(T.wideRowRows - 1) * T.wideRowGap
        VStack(alignment: .leading, spacing: T.shelfHeadGap) {
            ShelfHead(title: title, note: note)
            HScrollRow(leading: gutter, trailing: gutter + fade, spacing: T.tileGap, arrowMid: height / 2,
                       arrowLeading: T.px(10), trailingFade: fade, trailingGap: gap, pageStep: width + T.tileGap, shelfHover: hovering) {
                // a column at a time, so scrolling builds three rows where a page would build all of them. pages fill
                // row by row, and the last page keeps its empty columns so paging lines up.
                ForEach(0..<(count + per - 1) / per * columns, id: \.self) { slot in
                    let (page, column) = (slot / columns, slot % columns)
                    VStack(alignment: .leading, spacing: T.wideRowGap) {
                        ForEach(0..<T.wideRowRows, id: \.self) { row in
                            let index = page * per + row * columns + column
                            if index < count { cell(index).frame(width: cellW, height: T.wideRowH) }
                        }
                    }
                    .frame(width: cellW, height: height, alignment: .topLeading)
                }
            }
            // a reflow lands at once: the side player's own animation would move each tile from its old slot.
            .transaction(value: [CGFloat(columns), cellW]) { $0.animation = nil }
        }
        .modifier(ShelfHover(hovering: $hovering))
    }
}

private struct ShelfHover: ViewModifier {
    @Binding var hovering: Bool

    func body(content: Content) -> some View {
        content.contentShape(Rectangle()).onHover { on in
            // the shelf's arrows come with their own material.
            if on { InAppBackdrops.soon() }
            hovering = on
        }
    }
}

struct ShelfHead: View {
    let title: String
    var note: String? = nil
    var action: (() -> Void)? = nil
    var more: ShelfMore? = nil
    @Environment(\.pageContext.gutter) private var gutter

    var body: some View {
        HStack(alignment: .center, spacing: T.shelfHeadGap) {
            SectionHeading(title: title, note: note, action: action)
                .frame(maxWidth: .infinity, alignment: .leading)
            if let more { ActionButton(title: more.title, small: true, action: more.action) }
        }
        .padding(.leading, gutter)
        .padding(.trailing, more == nil ? 0 : gutter)
    }
}

struct SectionHeading: View {
    let title: String
    var note: String? = nil
    var action: (() -> Void)? = nil
    @Environment(\.pageInk) private var ink

    var body: some View {
        VStack(alignment: .leading, spacing: T.px(2)) {
            SectionTitle(title: title, action: action)
            if let note, !note.isEmpty { Text(note).font(.navia(T.textSM)).foregroundStyle(ink.t2.color) }
        }
    }
}

/// [`Shelf`]'s heading button.
struct ShelfMore {
    let title: String
    let action: () -> Void
}

/// a mask, opaque throughout at 0. it stays in place at 0, since adding or dropping a mask rebuilds the whole row.
/// opaque, then fading out over `fade` and clear over the last `gap`, laid out without measuring the row.
private struct TrailingFade: View {
    let fade: CGFloat
    let gap: CGFloat

    var body: some View {
        HStack(spacing: 0) {
            Rectangle()
            if fade > 0 {
                LinearGradient(stops: [.init(color: .black, location: 0), .init(color: .black.opacity(0.62), location: 0.38),
                                       .init(color: .black.opacity(0.22), location: 0.72), .init(color: .clear, location: 1)],
                               startPoint: .leading, endPoint: .trailing)
                    .frame(width: fade)
            }
            if gap > 0 { Color.clear.frame(width: gap) }
        }
    }
}

private struct PageWide: ViewModifier {
    @Environment(\.pageContext) private var ctx

    func body(content: Content) -> some View { content.frame(width: max(1, ctx.pageWidth), alignment: .leading) }
}

struct HScrollRow<Content: View>: View {
    var leading: CGFloat
    var trailing: CGFloat
    var spacing: CGFloat
    var arrowMid: CGFloat? = nil
    var arrowLeading: CGFloat? = nil
    /// A shelf's fade into the dock. It fades the cards only, and the right arrow stays at full strength.
    var trailingFade: CGFloat = 0
    var trailingGap: CGFloat = 0
    /// A soft edge this wide on whichever side has more to scroll. Zero for none.
    var edgeFade: CGFloat = 0
    var pageStep: CGFloat? = nil
    var shelfHover: Bool? = nil
    @ViewBuilder var content: Content
    @State private var position = ScrollPosition(idType: Int.self)
    @State private var ends = RowEnds()
    @State private var live = LiveGeometry()
    @State private var hovering = false
    @Environment(\.isSnapshot) private var isSnapshot

    struct RowGeometry: Equatable {
        var offset: CGFloat = 0
        var content: CGFloat = 0
        var container: CGFloat = 0
        var canLeft: Bool { offset > 1 }
        var canRight: Bool { offset < content - container - 1 }
    }

    struct RowEnds: Equatable {
        var left = false
        var right = false
    }

    private final class LiveGeometry {
        var geo = RowGeometry()
    }

    var body: some View {
        let row = stack
            .padding(.leading, leading)
            .padding(.trailing, trailing)
        if isSnapshot {
            // A fixed width: unconstrained, the row's natural width would widen the whole page in the offscreen render.
            row.modifier(PageWide()).clipped().mask(TrailingFade(fade: trailingFade, gap: trailingGap))
        } else {
            ScrollView(.horizontal) { row }
                .scrollIndicators(.never)
                .scrollPosition($position)
                .onScrollGeometryChange(for: RowGeometry.self) { g in
                    // from where the row rests, a leading inset in beside the sidebar, as `scrollTo(x:)` counts
                    RowGeometry(offset: g.contentOffset.x + g.contentInsets.leading,
                                content: g.contentSize.width + g.contentInsets.leading + g.contentInsets.trailing,
                                container: g.containerSize.width)
                } action: { _, new in
                    live.geo = new
                    let next = RowEnds(left: new.canLeft, right: new.canRight)
                    if next != ends { ends = next }
                }
                // one mask, kept at no fade too: adding or dropping a mask would rebuild the row.
                .mask {
                    Group { if edgeFade > 0 { edgeMask } else { TrailingFade(fade: trailingFade, gap: trailingGap) } }
                        .ignoresSafeArea(.container, edges: .leading)
                }
                .overlay(alignment: .topLeading) { if ends.left && ((shelfHover ?? hovering) || HoverDebug.forced("ShelfArrows")) { arrow(-1).padding(.leading, arrowLeading ?? leading - T.scrollArrowW / 2 - T.px(9)).padding(.top, arrowInset) } }
                .overlay(alignment: .topTrailing) { if ends.right && ((shelfHover ?? hovering) || HoverDebug.forced("ShelfArrows")) { arrow(1).padding(.trailing, T.px(10) + trailingGap).padding(.top, arrowInset) } }
                .onHover { on in
                    if on { InAppBackdrops.soon() }
                    hovering = on
                }
                #if DEBUG
                // With `-naviaForceHover ShelfArrows` rows start scrolled, so the left arrow shows.
                .task { if HoverDebug.forced("ShelfArrows") { try? await Task.sleep(for: .milliseconds(600)); position.scrollTo(x: T.px(400)) } }
                #endif
        }
    }

    @ViewBuilder private var stack: some View {
        if isSnapshot { HStack(alignment: .top, spacing: spacing) { content } } else { LazyHStack(alignment: .top, spacing: spacing) { content } }
    }

    private var arrowInset: CGFloat { (arrowMid ?? T.px(104)) - T.scrollArrowH / 2 }

    /// Clear for the outer quarter of the fade, then up to opaque.
    private var edgeMask: some View {
        HStack(spacing: 0) {
            if ends.left { fade(.leading) }
            Rectangle()
            if ends.right { fade(.trailing) }
        }
    }

    private func fade(_ edge: HorizontalEdge) -> some View {
        let stops: [Gradient.Stop] = [.init(color: .clear, location: 0), .init(color: .clear, location: 0.25), .init(color: .black, location: 1)]
        return LinearGradient(stops: stops, startPoint: edge == .leading ? .leading : .trailing, endPoint: edge == .leading ? .trailing : .leading)
            .frame(width: edgeFade)
    }

    private func arrow(_ direction: CGFloat) -> some View {
        ScrollArrowButton(direction: direction, label: direction < 0 ? L("Scroll left") : L("Scroll right"), key: "ShelfArrow") {
            let geo = live.geo
            let moved = pageStep.map { ((geo.offset / $0).rounded() + direction) * $0 } ?? geo.offset + direction * max(200, geo.container * 0.85)
            let target = min(max(0, moved), max(0, geo.content - geo.container))
            withAnimation(T.easeOut(T.shelfScroll)) { position.scrollTo(x: target) }
        }
    }
}

struct ScrollArrowButton: View {
    let direction: CGFloat
    let label: String
    let key: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: direction < 0 ? "chevron.compact.left" : "chevron.compact.right")
                .font(.system(size: T.scrollArrowGlyph, weight: T.scrollArrowWeight))
                .frame(width: T.scrollArrowW, height: T.scrollArrowH).contentShape(Capsule())
        }
        .buttonStyle(HoverFillStyle(key: key, shrinks: false))
        .materialPill(T.scrollArrowMaterial, flat: T.scrollArrowFill)
        .help(label)
        .accessibilityLabel(label)
    }
}

/// columns of at least `cell` and the width each stretches to (GPUI `grid_fit`).
func gridFit(width: CGFloat, cell: CGFloat, gap: CGFloat) -> (columns: Int, width: CGFloat) {
    let columns = max(1, Int((width + gap) / (cell + gap)))
    return (columns, (width - gap * CGFloat(columns - 1)) / CGFloat(columns))
}

/// lazily built rows, so a library of any size only creates what's on screen; `cell` gets the index and card width.
struct LazyCardGrid<Cell: View>: View {
    let count: Int
    var cardWidth: CGFloat = T.gridCard
    var rowSpacing: CGFloat = T.gridRowGap
    var gutter: CGFloat = T.gutter
    @ViewBuilder let cell: (Int, CGFloat) -> Cell
    @Environment(\.pageContext) private var ctx
    @Environment(\.isSnapshot) private var isSnapshot

    var body: some View {
        let usable = max(cardWidth, ctx.gridWidth - 2 * gutter)
        let fit = gridFit(width: usable, cell: cardWidth, gap: T.cardGap)
        let rows = (count + fit.columns - 1) / fit.columns
        Group {
            if isSnapshot {
                VStack(alignment: .leading, spacing: rowSpacing) { rowsView(0..<min(rows, 12), columns: fit.columns, width: fit.width) }
            } else {
                LazyVStack(alignment: .leading, spacing: rowSpacing) { rowsView(0..<rows, columns: fit.columns, width: fit.width) }
            }
        }
        .padding(.leading, gutter)
        .padding(.trailing, gutter)
    }

    private func rowsView(_ range: Range<Int>, columns: Int, width: CGFloat) -> some View {
        ForEach(range, id: \.self) { row in
            HStack(alignment: .top, spacing: T.cardGap) {
                ForEach(row * columns..<min(row * columns + columns, count), id: \.self) { index in
                    cell(index, width).frame(width: width, alignment: .topLeading)
                }
            }
        }
    }
}

/// The message for a page or list with nothing to show.
struct EmptyStateView: View {
    var symbol: String? = nil
    let title: String
    var hint: String? = nil
    var compact = false
    var actionTitle: String? = nil
    var action: (() -> Void)? = nil
    /// Shown under the hint, such as a sync's progress.
    var accessory: AnyView? = nil
    @Environment(\.pageInk) private var ink

    var body: some View {
        VStack(spacing: T.px(8)) {
            if let symbol {
                Image(systemName: symbol).font(.system(size: T.px(compact ? 26 : 34))).foregroundStyle(ink.t3.color).padding(.bottom, T.px(4))
            }
            Text(title).font(.navia(T.textLG, T.headingWeight)).foregroundStyle(T.t1.color).multilineTextAlignment(.center)
            if let hint {
                Text(hint).font(.navia(T.textMD)).foregroundStyle(ink.t2.color).multilineTextAlignment(.center).lineSpacing(T.px(2)).frame(maxWidth: T.px(380))
            }
            if let actionTitle, let action {
                ActionButton(title: actionTitle, action: action)
                    .padding(.top, T.px(8))
            }
            if let accessory { accessory.padding(.top, T.px(8)) }
        }
        .modifier(PageStateSlot(compact: compact))
    }
}

struct PageLoadingView: View {
    var compact = false
    @State private var shown = false
    @Environment(\.pageInk) private var ink

    var body: some View {
        Spinner(color: ink.t3, side: T.pageSpinner)
            .opacity(shown ? 1 : 0)
            .animation(T.ease(T.pageFade), value: shown)
            .modifier(PageStateSlot(compact: compact))
            .task {
                try? await Task.sleep(for: .seconds(T.pageSpinnerDelay))
                shown = true
            }
    }
}

private struct PageStateSlot: ViewModifier {
    let compact: Bool
    @Environment(\.pageContext.tableLeading) private var tableLeading
    @Environment(\.pageContext.tableTrailing) private var tableTrailing
    @Environment(\.inPageScroll) private var inPageScroll

    func body(content: Content) -> some View {
        content
            .frame(maxWidth: .infinity)
            .padding(.vertical, compact ? T.px(36) : T.px(80))
            .padding(.horizontal, T.gutter)
            .padding(.leading, inPageScroll ? 0 : tableLeading)
            .padding(.trailing, inPageScroll ? 0 : tableTrailing)
    }
}

/// What an empty page says. While the library isn't ready it says why, otherwise the page's own wording.
struct LibraryEmptyState: View {
    let library: any LibraryViewModel
    var symbol: String? = nil
    let title: String
    var hint: String? = nil

    var body: some View {
        switch library.state {
        case .ready: EmptyStateView(symbol: symbol, title: title, hint: hint)
        case .opening: PageLoadingView()
        case .noServer: EmptyStateView(symbol: "music.note.list", title: L("No server connected"),
                                       hint: L("Navia plays music from a Navidrome server. Sign in from Settings."))
        case .syncing: EmptyStateView(symbol: "music.note.list", title: L("Syncing library"),
                                      accessory: AnyView(SyncPageMeter(library: library)))
        case .unreachable: EmptyStateView(symbol: "exclamationmark.triangle.fill", title: L("Can't reach the server"), hint: L("Check the address and your connection."))
        case .syncFailed: EmptyStateView(symbol: "exclamationmark.triangle.fill", title: L("Couldn't finish syncing"), hint: L("Part of the library may be missing. Navia will try again."))
        }
    }
}

/// Creates a page's list model once for the life of the page.
@MainActor final class Once<Value> {
    private var value: Value?
    var current: Value? { value }
    func get(_ make: () -> Value) -> Value {
        if let value { return value }
        let made = make()
        value = made
        return made
    }
}

/// A page header's action row. Trailing controls sit at the right end, or wrap to their own line when there's no
/// room. `pushTrailing: false` keeps them right after the leading ones.
struct ActionRow<Leading: View, Trailing: View>: View {
    var spacing: CGFloat
    var pushTrailing = true
    @ViewBuilder let leading: Leading
    @ViewBuilder let trailing: Trailing

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: spacing) {
                leading
                if pushTrailing { Spacer(minLength: 0) }
                trailing
            }
            VStack(alignment: .leading, spacing: spacing) {
                HStack(spacing: spacing) { leading }
                HStack(spacing: spacing) { trailing }
            }
        }
    }
}
