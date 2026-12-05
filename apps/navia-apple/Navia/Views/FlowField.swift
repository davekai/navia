import AppKit
import SwiftUI

func flowColors(hue deg: Double) -> [RGBA] {
    let lead = deg * .pi / 180
    return [flowVivid(l: T.flowBaseL, h: lead)] + zip(T.flowHueSteps, T.flowBlobL).map { step, l in flowVivid(l: l, h: lead + step * .pi / 180) }
}

func warmed(_ h: Double) -> Double {
    let d = (h + 720).truncatingRemainder(dividingBy: 360)
    return T.flowMuddy.contains(d) ? T.roundupWarmHue : d
}

func fitOKLCH(l: Double, c: Double, hue: Double) -> RGBA {
    OKLCH.fit(l: l, c: c, h: hue * .pi / 180)
}

private func flowVivid(l: Double, h: Double) -> RGBA {
    let deg = (h * 180 / .pi + 720).truncatingRemainder(dividingBy: 360)
    let muddy = T.flowMuddy
    let h = !muddy.contains(deg) ? h : (deg - muddy.lowerBound < muddy.upperBound - deg ? muddy.lowerBound - 10 : muddy.upperBound + 10) * .pi / 180
    return OKLCH.fit(l: l, c: T.flowChroma, h: h)
}

private let flowRests = [CGPoint(x: 0.2, y: 0.2), CGPoint(x: 0.85, y: 0.45), CGPoint(x: 0.3, y: 0.85), CGPoint(x: 0.75, y: 0.95)]

struct StillField: View {
    let colors: [RGBA]
    var shaded = true
    var body: some View {
        GeometryReader { g in
            let w = g.size.width, h = g.size.height
            ZStack {
                colors[0].color
                ForEach(Array(colors.dropFirst().prefix(flowRests.count).enumerated()), id: \.offset) { i, c in
                    Ellipse()
                        .fill(RadialGradient(stops: zip(T.flowStops, T.flowStopAt).map { .init(color: c.opacity($0.0).color, location: $0.1) },
                                             center: .center, startRadius: 0, endRadius: h * T.flowBlob.long / 2))
                        .scaleEffect(x: 1, y: T.flowBlob.short / T.flowBlob.long)
                        .frame(width: h * T.flowBlob.long, height: h * T.flowBlob.long)
                        .rotationEffect(.radians(Double(i) * 0.9))
                        .position(x: flowRests[i].x * w, y: flowRests[i].y * h)
                }
                LinearGradient(colors: [.clear, .black.opacity(shaded ? T.flowShade : 0)], startPoint: .top, endPoint: .bottom)
                    .frame(height: h * T.flowShadeReach)
                    .frame(maxHeight: .infinity, alignment: .bottom)
            }
        }
    }
}
