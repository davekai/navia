import CoreAudio
import Foundation

/// calls `changed` on the main queue when outputs come or go or the default output changes. stops when released.
final class OutputDevicesWatch {
    private let listener: AudioObjectPropertyListenerBlock
    private nonisolated static let watched = [kAudioHardwarePropertyDevices, kAudioHardwarePropertyDefaultOutputDevice]

    init(changed: @escaping @MainActor () -> Void) {
        listener = { _, _ in MainActor.assumeIsolated { changed() } }
        for selector in Self.watched {
            var address = Self.address(selector)
            AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &address, .main, listener)
        }
    }

    isolated deinit {
        for selector in Self.watched {
            var address = Self.address(selector)
            AudioObjectRemovePropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &address, .main, listener)
        }
    }

    private nonisolated static func address(_ selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
    }
}
