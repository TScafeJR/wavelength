// Decodes pictures for the browser that its own decoders do not read, such as AVIF and HEIC,
// with the system's ImageIO.
//
// Run by the browser, never by a page, and kept from the network and from writing files. It
// answers one picture after another for as long as the browser runs. Each picture comes on
// standard input as its length in eight bytes, the highest first, and then its content. Each
// answer is the width and the height in four bytes each, the highest first, and then the pixels
// row by row as red, green, blue and alpha, not premultiplied. A picture that cannot be read is
// answered with a width and height of nothing.

import CoreGraphics
import Foundation
import ImageIO

let input = FileHandle.standardInput
let output = FileHandle.standardOutput
/// The most a picture may weigh, and how many pixels it may have.
let heaviest = 64 << 20
let most = 40_000_000

func read(_ count: Int) -> Data? {
    var data = Data()
    while data.count < count {
        let part = input.readData(ofLength: min(count - data.count, 1 << 20))
        if part.isEmpty { return nil }
        data.append(part)
    }
    return data
}

func number(_ data: Data) -> Int {
    data.reduce(0) { ($0 << 8) | Int($1) }
}

func bytes(_ value: Int, _ count: Int) -> Data {
    Data((0..<count).reversed().map { UInt8((value >> ($0 * 8)) & 0xff) })
}

/// The pixels of a picture, or nothing.
func decode(_ data: Data) -> (Int, Int, Data)? {
    guard let source = CGImageSourceCreateWithData(data as CFData, nil),
          let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else { return nil }
    let (width, height) = (image.width, image.height)
    guard width > 0, height > 0, width * height <= most,
          let space = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }
    var pixels = [UInt8](repeating: 0, count: width * height * 4)
    let drawn = pixels.withUnsafeMutableBytes { buffer -> Bool in
        guard let context = CGContext(
            data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8,
            bytesPerRow: width * 4, space: space,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return false }
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        return true
    }
    guard drawn else { return nil }
    // The browser takes colours as they are, not already multiplied by how much they cover.
    for at in stride(from: 0, to: pixels.count, by: 4) {
        let alpha = Int(pixels[at + 3])
        if alpha == 0 || alpha == 255 { continue }
        for channel in 0..<3 {
            pixels[at + channel] = UInt8(min(255, (Int(pixels[at + channel]) * 255 + alpha / 2) / alpha))
        }
    }
    return (width, height, Data(pixels))
}

while let head = read(8) {
    let length = number(head)
    guard length <= heaviest, let picture = read(length) else { break }
    if let (width, height, pixels) = decode(picture) {
        output.write(bytes(width, 4) + bytes(height, 4))
        output.write(pixels)
    } else {
        output.write(bytes(0, 4) + bytes(0, 4))
    }
}
