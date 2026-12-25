// Sets the size of the main display of a test machine: display.swift WIDTH HEIGHT
import CoreGraphics
import Foundation

let sizes = CommandLine.arguments.dropFirst().compactMap { Int($0) }
guard sizes.count == 2 else { exit(2) }
let display = CGMainDisplayID()
let options = [kCGDisplayShowDuplicateLowResolutionModes: true] as CFDictionary
let modes = CGDisplayCopyAllDisplayModes(display, options) as? [CGDisplayMode] ?? []
print("now \(CGDisplayPixelsWide(display)) x \(CGDisplayPixelsHigh(display))")
print("offered " + modes.map { "\($0.width)x\($0.height)" }.joined(separator: " "))
guard let mode = modes.first(where: { $0.width == sizes[0] && $0.height == sizes[1] }) else {
    print("no such size")
    exit(1)
}
let result = CGDisplaySetDisplayMode(display, mode, nil)
print("set: \(result.rawValue)")
exit(result == .success ? 0 : 1)
