import AppKit
import SwiftUI

struct UpdatePill: View {
    let shell: ShellModel
    @Environment(\.chromeInactive) private var inactive

    var body: some View {
        @Bindable var updates = AppUpdates.shared
        let theme = shell.theme
        GlassGroup {
            TextPillButton(symbol: nil, title: L("Update"), glyph: AnyView(
                Image(systemName: "arrow.down.circle.fill")
                    .symbolRenderingMode(.palette)
                    .foregroundStyle(theme.onAccent.color, T.chromeInk(theme.accent, inactive: inactive).color)
                    .font(.system(size: T.updateGlyph))
            )) {
                updates.noticeShown.toggle()
            }
        }
        .popover(isPresented: $updates.noticeShown, arrowEdge: .bottom) { UpdatePopover(shell: shell) }
    }
}

private struct UpdatePopover: View {
    let shell: ShellModel

    var body: some View {
        let updates = AppUpdates.shared
        VStack(alignment: .leading, spacing: T.updatePopGap) {
            HStack(spacing: T.updatePopHeadGap) {
                Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: T.updatePopIcon, height: T.updatePopIcon)
                VStack(alignment: .leading, spacing: 0) {
                    Text(L("Navia {version} is available", ["version": updates.newer ?? ""])).font(.navia(T.textLG, T.headingWeight))
                    Text(L("You have {version}", ["version": updates.installedVersion])).font(.navia(T.textSM)).foregroundStyle(.secondary)
                }
            }
            HStack {
                Button(L("More Info")) { updates.moreInfo() }.controlSize(.large)
                Spacer()
                Button(L("Later")) { updates.putOff() }.controlSize(.large)
                Button(L("Download")) { updates.download() }.buttonStyle(.borderedProminent).controlSize(.large)
            }
            .tint(shell.theme.accent.color)
        }
        .padding(T.updatePopPad)
        .frame(width: T.updatePopW)
    }
}
