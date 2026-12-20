import SwiftUI

/// The small "E" after a title the server flags explicit, sized from the text beside it.
struct ExplicitMark: View {
    let size: CGFloat

    var body: some View {
        Text(verbatim: "E")
            .font(.system(size: size * Self.letter, weight: T.glyphWeight))
            .foregroundStyle(T.explicitInk.color)
            .frame(width: size * Self.side, height: size * Self.side)
            .background(Self.shape.fill(T.explicitFill.color))
            .fixedSize()
            .help(L("Explicit"))
            .accessibilityLabel(L("Explicit"))
    }

    static let letter: CGFloat = 0.68, side: CGFloat = 0.85, gap: CGFloat = 0.27
    static let shape = RoundedRectangle(cornerRadius: 3, style: .continuous)

    @MainActor private static var images: [CGFloat: NSImage] = [:]

    @MainActor static func image(size: CGFloat) -> NSImage {
        if let image = images[size] { return image }
        let gap = size * Self.gap, side = size * Self.side
        let image = NSImage(size: NSSize(width: gap + side, height: side), flipped: false) { _ in
            guard let context = NSGraphicsContext.current?.cgContext else { return false }
            let box = CGRect(x: gap, y: 0, width: side, height: side)
            context.addPath(Self.shape.path(in: box).cgPath)
            context.setFillColor(NSColor(T.explicitFill.color).cgColor)
            context.fillPath()
            let letter = NSAttributedString(string: "E", attributes: [.font: NSFont.systemFont(ofSize: size * Self.letter, weight: T.glyphWeight.ns), .foregroundColor: NSColor(T.explicitInk.color)])
            let used = letter.size()
            letter.draw(at: NSPoint(x: box.midX - used.width / 2, y: box.midY - used.height / 2))
            return true
        }
        images[size] = image
        return image
    }
}

extension Text {
    @MainActor init(title: String, explicit: Bool, size: CGFloat, weight: NSFont.Weight) {
        guard explicit else { self.init(verbatim: title); return }
        let markSize = max(T.titleMarkMin, size * T.titleMarkRatio) / ExplicitMark.letter
        let raise = (NSFont.systemFont(ofSize: size, weight: weight).capHeight - markSize * ExplicitMark.side) / 2
        let mark = Text(Image(nsImage: ExplicitMark.image(size: markSize)).renderingMode(.original)).baselineOffset(raise).accessibilityLabel(L("Explicit"))
        self.init("\(Text(verbatim: title))\u{2060}\(mark)")
    }
}

/// title and explicit mark on one line, so only the title truncates.
struct TitledText: View {
    let title: String
    let explicit: Bool
    let size: CGFloat
    var weight: Font.Weight = T.bodyWeight

    var body: some View {
        HStack(spacing: size * ExplicitMark.gap) {
            Text(title).font(.navia(size, weight)).lineLimit(1).truncationMode(.tail).fullTextHelp(title)
            if explicit { ExplicitMark(size: size) }
        }
    }
}
