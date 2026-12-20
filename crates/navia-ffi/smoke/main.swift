// Smoke test for the generated bindings. Makes no sound and needs no server: it calls one
// sync function, lists devices, and checks an async call fails cleanly on a closed port.
import Foundation

print("core version:", naviaCoreVersion())
let devices = try outputDevices()
print("output devices:", devices.count, "default present:", devices.contains { $0.isDefault })
switch await probeServer(address: "http://127.0.0.1:9", username: "smoke", password: "smoke") {
case .connected, .found:
    print("FAIL: a closed port should not answer")
    exit(1)
case let other:
    print("probe failed as expected:", other)
}
print("OK")
