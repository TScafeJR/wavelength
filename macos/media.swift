// Plays video and sound for the browser, with the system's AVFoundation.
//
// Run by the browser, never by a page: one program for each media element that plays. It
// fetches what it plays itself, plays the sound itself, and hands the browser the pictures,
// made as small as the element they are shown in.
//
// What it is told comes on standard input, one line each, the parts apart by tabs:
//   open <url> | play | pause | seek <seconds> | volume <0 to 1> | muted <0 or 1>
//   | loop <0 or 1> | rate <rate> | size <width> <height>
// What it says goes on standard output as a kind of message in one byte, then the rest:
//   E, the length in four bytes, the highest first, and a line of text:
//     meta <duration> <width> <height> | playing | paused | waiting | ended | time <seconds>
//     | error <what went wrong>
//   F, the width and the height in four bytes each, the time in eight, and the pixels row by
//     row as red, green, blue and alpha.

import AVFoundation
import CoreImage
import Foundation

let output = FileHandle.standardOutput
let writing = NSLock()

func bytes(_ value: UInt64, _ count: Int) -> Data {
    Data((0..<count).reversed().map { UInt8((value >> (UInt64($0) * 8)) & 0xff) })
}

func send(_ data: Data) {
    writing.lock()
    output.write(data)
    writing.unlock()
}

func say(_ text: String) {
    let line = Data(text.utf8)
    send(Data("E".utf8) + bytes(UInt64(line.count), 4) + line)
}

final class Player: NSObject {
    let player = AVPlayer()
    var video: AVPlayerItemVideoOutput?
    var looping = false
    var wanted = (width: 640, height: 360)
    var watchers: [NSKeyValueObservation] = []
    var clock: Any?
    var pulling: Timer?
    let drawing = CIContext(options: [.cacheIntermediates: false])
    let space = CGColorSpace(name: CGColorSpace.sRGB)!

    func open(_ address: String) {
        guard let url = URL(string: address) else { return say("error\tthe address is not one") }
        let item = AVPlayerItem(url: url)
        let video = AVPlayerItemVideoOutput(pixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
        ])
        item.add(video)
        self.video = video
        player.automaticallyWaitsToMinimizeStalling = true
        player.replaceCurrentItem(with: item)
        watchers = [
            item.observe(\.status) { item, _ in
                switch item.status {
                case .readyToPlay:
                    let length = item.duration.seconds
                    let size = item.presentationSize
                    let duration = length.isFinite ? String(length) : "inf"
                    say("meta\t\(duration)\t\(Int(size.width))\t\(Int(size.height))")
                case .failed:
                    say("error\t\(item.error?.localizedDescription ?? "it could not be played")")
                default: break
                }
            },
            item.observe(\.presentationSize) { item, _ in
                let size = item.presentationSize
                if size.width > 0 && item.status == .readyToPlay {
                    let length = item.duration.seconds
                    let duration = length.isFinite ? String(length) : "inf"
                    say("meta\t\(duration)\t\(Int(size.width))\t\(Int(size.height))")
                }
            },
            player.observe(\.timeControlStatus) { player, _ in
                switch player.timeControlStatus {
                case .playing: say("playing")
                case .paused: say("paused")
                case .waitingToPlayAtSpecifiedRate: say("waiting")
                @unknown default: break
                }
            },
        ]
        NotificationCenter.default.addObserver(
            forName: .AVPlayerItemDidPlayToEndTime, object: item, queue: .main
        ) { [weak self] _ in
            guard let self else { return }
            if self.looping {
                self.player.seek(to: .zero)
                self.player.play()
            } else {
                say("ended")
            }
        }
        let quarter = CMTime(seconds: 0.25, preferredTimescale: 600)
        clock = player.addPeriodicTimeObserver(forInterval: quarter, queue: .main) { time in
            say("time\t\(time.seconds)")
        }
        pulling = Timer.scheduledTimer(withTimeInterval: 1.0 / 60.0, repeats: true) { [weak self] _ in
            self?.pull()
        }
    }

    /// Hands over the picture of now, if it is a new one.
    func pull() {
        guard let video else { return }
        let now = video.itemTime(forHostTime: CACurrentMediaTime())
        guard video.hasNewPixelBuffer(forItemTime: now),
              let buffer = video.copyPixelBuffer(forItemTime: now, itemTimeForDisplay: nil) else { return }
        var picture = CIImage(cvPixelBuffer: buffer)
        let whole = picture.extent.size
        guard whole.width > 0, whole.height > 0 else { return }
        // No larger than the element it is shown in, nor than it is.
        let scale = min(1.0, Double(wanted.width) / whole.width, Double(wanted.height) / whole.height)
        let width = max(1, Int((whole.width * scale).rounded()))
        let height = max(1, Int((whole.height * scale).rounded()))
        picture = picture.transformed(by: CGAffineTransform(
            scaleX: CGFloat(width) / whole.width, y: CGFloat(height) / whole.height))
        var pixels = Data(count: width * height * 4)
        pixels.withUnsafeMutableBytes { buffer in
            guard let base = buffer.baseAddress else { return }
            drawing.render(picture, toBitmap: base, rowBytes: width * 4,
                           bounds: CGRect(x: 0, y: 0, width: width, height: height),
                           format: .RGBA8, colorSpace: space)
        }
        let time = now.seconds.isFinite ? now.seconds : 0
        send(Data("F".utf8) + bytes(UInt64(width), 4) + bytes(UInt64(height), 4)
            + bytes(time.bitPattern, 8) + pixels)
    }

    func told(_ line: String) {
        let parts = line.split(separator: "\t", omittingEmptySubsequences: false).map(String.init)
        let number = { (at: Int) -> Double in parts.count > at ? Double(parts[at]) ?? 0 : 0 }
        switch parts.first ?? "" {
        case "open" where parts.count > 1: open(parts[1])
        case "play": player.play()
        case "pause": player.pause()
        case "seek":
            let to = CMTime(seconds: number(1), preferredTimescale: 600)
            player.seek(to: to, toleranceBefore: .zero, toleranceAfter: .zero) { _ in
                say("time\t\(self.player.currentTime().seconds)")
            }
        case "volume": player.volume = Float(min(1, max(0, number(1))))
        case "muted": player.isMuted = number(1) != 0
        case "loop": looping = number(1) != 0
        case "rate": player.rate = Float(number(1))
        case "size": wanted = (max(1, Int(number(1))), max(1, Int(number(2))))
        default: break
        }
    }
}

let player = Player()
// Lines are read beside the main thread, where everything is done.
Thread.detachNewThread {
    while let line = readLine() {
        DispatchQueue.main.async { player.told(line) }
    }
    // The browser has gone, or no longer wants this.
    exit(0)
}
RunLoop.main.run()
