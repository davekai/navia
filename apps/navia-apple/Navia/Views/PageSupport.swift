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
    static func bottom(hasBar: Bool) -> CGFloat { T.px(48) + (hasBar ? T.barH + T.panelGap + T.px(24) : 0) }
    static var top: CGFloat { T.topbarH + T.contentTop }
    static var rowTop: CGFloat { T.topbarH + T.chipGap }
}

struct PageScroll<Row: View, Content: View>: View {
    var glow: URL? = nil
    /// Nil for a page under the top bar. A value places the page below other content, clipped at its top.
    var top: CGFloat? = nil
    var keep = "page"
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
                            section.modifier(LandSection(index: index, pageSince: pageSince))
                        }
                    }
                }
            }
            .padding(.top, top ?? (rows.isEmpty ? PagePadding.top : PagePadding.rowTop))
        }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.bottom, PagePadding.bottom(hasBar: hasBar))
            .padding(.trailing, dockUnder)
            .environment(\.inPageScroll, true)
            .background(alignment: .top) { if let glow { PageBackdrop(top: .glow(glow)) } }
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
                .scrolledTopFade()
        }
    }
}

extension PageScroll where Row == EmptyView {
    init(glow: URL? = nil, top: CGFloat? = nil, keep: String = "page", @ViewBuilder content: () -> Content) {
        self.init(glow: glow, top: top, keep: keep, row: { EmptyView() }, content: content)
    }
}

struct PageTint: View {
    let base: RGBA

    init(hex: String) { base = RGBA(hex: hex) ?? T.bg }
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

/// The blur and fade under the top bar for content SwiftUI's scroll edge effect can't reach.
struct TopEdgeFade: View {
    @Environment(\.isSnapshot) private var isSnapshot

    var body: some View {
        if !isSnapshot {
            EdgeBlurView(radius: T.barUnderBlur)
                .frame(height: T.topbarH + T.px(20))
                .frame(maxWidth: .infinity)
                .allowsHitTesting(false)
        }
    }
}

/// The blur itself, faded out over its lower 45%. It drops the material's tint so flat pages stay flat.
/// SwiftUI's materials are window-server backdrops in a translucent window and can lag the content by a frame,
/// so this uses AppKit's effect with the backdrop kept in the app. `.active` keeps it the same when unfocused.
struct EdgeBlurView: NSViewRepresentable {
    var edge: VerticalEdge = .top
    var radius: CGFloat?
    var fade: CGFloat = 0
    var corner: CGFloat = 0

    func makeNSView(context: Context) -> EdgeBlurNSView { EdgeBlurNSView(edge: edge, radius: radius, fade: fade, corner: corner) }
    func updateNSView(_ nsView: EdgeBlurNSView, context: Context) {}
}

final class EdgeBlurNSView: NSView {
    private let effect = InAppEffectView()
    private let fade = CAGradientLayer()
    private let edge: VerticalEdge
    private let fadeIn: CGFloat

    init(edge: VerticalEdge, radius: CGFloat?, fade fadeIn: CGFloat, corner: CGFloat) {
        self.edge = edge
        self.fadeIn = fadeIn
        super.init(frame: .zero)
        wantsLayer = true
        if corner > 0, let layer {
            layer.cornerRadius = corner
            layer.cornerCurve = .continuous
            // y runs up here, so max y is the top.
            layer.maskedCorners = [.layerMinXMaxYCorner, .layerMaxXMaxYCorner]
            layer.masksToBounds = true
        }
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
        fade.locations = edge == .top ? [0, 0.55, 1] : [0, 0, 1]
        fade.startPoint = CGPoint(x: 0.5, y: 1)
        fade.endPoint = CGPoint(x: 0.5, y: 0)
        layer?.mask = fade
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func layout() {
        super.layout()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        effect.frame = bounds
        fade.frame = bounds
        if edge == .bottom, bounds.height > 0 {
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
                if let blurRadius, let filters = layer.filters {
                    let blurs = filters.filter(Self.isBlur).map { $0 as AnyObject }
                    if blurs.contains(where: { ($0.value(forKey: "inputRadius") as? NSNumber)?.doubleValue != Double(blurRadius) }) {
                        for blur in blurs { blur.setValue(blurRadius, forKey: "inputRadius") }
                        layer.filters = filters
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

/// Fades `TopEdgeFade` in across the window's top once a scroll view moves. The opacity follows the scroll
/// position over a short ramp, because an animated switch at a threshold can flicker back and forth.
private struct ScrolledTopFade: ViewModifier {
    @State private var opacity: Double = 0

    /// Over how many points the fade comes in.
    private var ramp: CGFloat { T.px(28) }

    func body(content: Content) -> some View {
        content
            .onScrollGeometryChange(for: Double.self, of: { geo in
                let moved = geo.contentOffset.y + geo.contentInsets.top
                // Steps of 1/32 so scrolling well past the ramp doesn't update the state every frame.
                return (Double(max(0, min(1, moved / ramp))) * 32).rounded() / 32
            }) { _, value in
                opacity = value
                #if DEBUG
                EdgeFadeLog.record(value)
                #endif
            }
            .overlay(alignment: .top) {
                TopEdgeFade()
                    // Runs the full window width so no edge shows beside the sidebar or the dock.
                    // Never quite 0, or SwiftUI drops the material's backdrop layer and rebuilds it each time the page leaves the top.
                    .opacity(max(opacity, 0.001))
            }
    }
}

#if DEBUG
/// Every change of the scroll fade's opacity with its time, for CoreCheck's `edgeLog`.
@MainActor enum EdgeFadeLog {
    static var entries: [(CFTimeInterval, Double)] = []
    static func record(_ value: Double) {
        entries.append((CACurrentMediaTime(), value))
        if entries.count > 4000 { entries.removeFirst(1000) }
    }
}
#endif

extension View {
    func scrolledTopFade() -> some View { modifier(ScrolledTopFade()) }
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
                    Image(systemName: "chevron.right").font(.system(size: T.px(17), weight: .bold)).foregroundStyle(ink.t2.color)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        } else {
            label
        }
    }

    private var label: some View {
        Text(title).font(.navia(T.textSection, .semibold)).tracking(-0.012 * T.textSection)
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
        let width = ctx.gridWidth - 2 * gutter - fade
        let (columns, fit) = gridFit(width: width, cell: T.wideRowMinW, gap: T.tileGap)
        let cellW = max(0, fit)
        let per = columns * T.wideRowRows
        let height = CGFloat(T.wideRowRows) * T.wideRowH + CGFloat(T.wideRowRows - 1) * T.wideRowGap
        VStack(alignment: .leading, spacing: T.shelfHeadGap) {
            ShelfHead(title: title, note: note)
            HScrollRow(leading: gutter, trailing: gutter + fade, spacing: T.tileGap, arrowMid: height / 2,
                       arrowLeading: T.px(10), trailingFade: fade, trailingGap: gap, pageStep: width + T.tileGap, shelfHover: hovering) {
                ForEach(0..<(count + per - 1) / per, id: \.self) { page in
                    VStack(alignment: .leading, spacing: T.wideRowGap) {
                        ForEach(0..<T.wideRowRows, id: \.self) { row in
                            HStack(spacing: T.tileGap) {
                                ForEach(0..<columns, id: \.self) { column in
                                    let index = page * per + row * columns + column
                                    if index < count { cell(index).frame(width: cellW, height: T.wideRowH) }
                                }
                            }
                        }
                    }
                    .frame(width: width, height: height, alignment: .topLeading)
                }
            }
        }
        .modifier(ShelfHover(hovering: $hovering))
    }
}

private struct ShelfHover: ViewModifier {
    @Binding var hovering: Bool

    func body(content: Content) -> some View { content.contentShape(Rectangle()).onHover { hovering = $0 } }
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
private struct TrailingFade: View {
    let fade: CGFloat
    let gap: CGFloat

    var body: some View {
        GeometryReader { geo in
            let w = max(1, geo.size.width)
            LinearGradient(stops: [.init(color: .black, location: max(0, 1 - (fade + gap) / w)),
                                   .init(color: .black.opacity(0.62), location: max(0, 1 - (fade * 0.62 + gap) / w)),
                                   .init(color: .black.opacity(0.22), location: max(0, 1 - (fade * 0.28 + gap) / w)),
                                   .init(color: .clear, location: max(0, 1 - gap / w))],
                           startPoint: .leading, endPoint: .trailing)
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
                    RowGeometry(offset: g.contentOffset.x, content: g.contentSize.width, container: g.containerSize.width)
                } action: { _, new in
                    live.geo = new
                    let next = RowEnds(left: new.canLeft, right: new.canRight)
                    if next != ends { ends = next }
                }
                .mask {
                    Group { if edgeFade > 0 { edgeMask } else { Rectangle() } }
                        .mask(TrailingFade(fade: trailingFade, gap: trailingGap))
                        .ignoresSafeArea(.container, edges: .leading)
                }
                .overlay(alignment: .topLeading) { if ends.left && ((shelfHover ?? hovering) || HoverDebug.forced("ShelfArrows")) { arrow(-1).padding(.leading, arrowLeading ?? leading - T.scrollArrowW / 2 - T.px(9)).padding(.top, arrowInset) } }
                .overlay(alignment: .topTrailing) { if ends.right && ((shelfHover ?? hovering) || HoverDebug.forced("ShelfArrows")) { arrow(1).padding(.trailing, T.px(10) + trailingGap).padding(.top, arrowInset) } }
                .onHover { hovering = $0 }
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
                .font(.system(size: T.scrollArrowGlyph, weight: .light))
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
            Text(title).font(.navia(T.textLG, .semibold)).foregroundStyle(T.t1.color).multilineTextAlignment(.center)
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
