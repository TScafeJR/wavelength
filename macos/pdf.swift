// Draws the pages of a PDF for the browser, with the system's PDFKit.
//
// Run by the browser, never by a page, and kept from the network and from writing files. The
// document comes first on standard input: its length in eight bytes, the highest first, and then
// its content. The answer is a line "pages" with their number and the title, and a line for each
// with its width and height in points, or a line "error" or "locked".
//
// After that every line asks for something of a page. "draw" with the page and a width in pixels
// is answered by a line "picture" with the page, the width and the height, followed by the
// pixels. "text" with the page is answered by a line "text" with the page and how many lines
// follow: each the left, top, width and height of a line of text or a link, a letter that says
// which, and the text or where the link leads.

import AppKit
import Foundation
import PDFKit

let input = FileHandle.standardInput
let output = FileHandle.standardOutput

func write(_ text: String) {
    output.write(Data(text.utf8))
}

func read(_ count: Int) -> Data? {
    var data = Data()
    while data.count < count {
        let part = input.readData(ofLength: min(count - data.count, 1 << 20))
        if part.isEmpty { return nil }
        data.append(part)
    }
    return data
}

func clean(_ text: String) -> String {
    text.components(separatedBy: .controlCharacters).joined(separator: " ")
}

guard let head = read(8) else { exit(1) }
let length = head.reduce(UInt64(0)) { $0 << 8 | UInt64($1) }
guard length < 1 << 31, let data = read(Int(length)), let document = PDFDocument(data: data),
    document.pageCount > 0
else {
    write("error\n")
    exit(0)
}
if document.isLocked {
    write("locked\n")
    exit(0)
}

func turned(_ page: PDFPage) -> Bool {
    page.rotation % 180 != 0
}

func size(_ page: PDFPage) -> CGSize {
    let box = page.bounds(for: .cropBox)
    return turned(page) ? CGSize(width: box.height, height: box.width) : box.size
}

let title = document.documentAttributes?[PDFDocumentAttribute.titleAttribute] as? String
write("pages \(document.pageCount) \(clean(title ?? ""))\n")
var sizes = ""
for index in 0..<document.pageCount {
    let size = document.page(at: index).map(size) ?? CGSize(width: 612, height: 792)
    sizes += "\(Double(size.width)) \(Double(size.height))\n"
}
write(sizes)

func draw(_ index: Int, _ width: Int) {
    guard let page = document.page(at: index) else { return }
    let points = size(page)
    guard points.width > 0, points.height > 0, width > 0, width <= 8192 else { return }
    let scale = CGFloat(width) / points.width
    let height = max(1, min(32768, Int((points.height * scale).rounded())))
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    guard width * height <= 1 << 27,
        let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
            space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue),
        let pixels = context.data
    else { return }
    context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
    context.fill(CGRect(x: 0, y: 0, width: width, height: height))
    context.interpolationQuality = .high
    context.scaleBy(x: scale, y: scale)
    page.draw(with: .cropBox, to: context)
    context.flush()
    write("picture \(index) \(width) \(height)\n")
    output.write(Data(bytesNoCopy: pixels, count: width * height * 4, deallocator: .none))
}

func text(_ index: Int) {
    guard let page = document.page(at: index) else { return }
    let box = page.bounds(for: .cropBox)
    var lines: [String] = []
    func add(_ rect: CGRect, _ kind: String, _ what: String) {
        let top = box.maxY - rect.maxY
        lines.append(
            "\(Double(rect.minX - box.minX)) \(Double(top)) \(Double(rect.width)) \(Double(rect.height)) \(kind) \(what)\n"
        )
    }
    // On turned pages places would have to be turned, too.
    if page.rotation == 0 {
        for line in page.selection(for: box)?.selectionsByLine() ?? [] {
            let what = clean(line.string ?? "")
            if !what.trimmingCharacters(in: .whitespaces).isEmpty && lines.count < 4000 {
                add(line.bounds(for: page), "t", what)
            }
        }
        for note in page.annotations where note.type == "Link" {
            let action = note.action as? PDFActionURL
            if let url = note.url ?? action?.url, ["http", "https"].contains(url.scheme?.lowercased()) {
                add(note.bounds, "l", clean(url.absoluteString))
            } else {
                let goTo = note.action as? PDFActionGoTo
                if let target = (note.destination ?? goTo?.destination)?.page {
                    add(note.bounds, "p", String(document.index(for: target)))
                }
            }
        }
    }
    write("text \(index) \(lines.count)\n" + lines.joined())
}

while let line = readLine() {
    let words = line.split(separator: " ")
    guard words.count >= 2, let index = Int(words[1]), index >= 0, index < document.pageCount else {
        continue
    }
    autoreleasepool {
        switch words[0] {
        case "draw": if words.count == 3, let width = Int(words[2]) { draw(index, width) }
        case "text": text(index)
        default: break
        }
    }
}
