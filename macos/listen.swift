// Listens to the microphone and writes down what is said, for web pages that take speech.
//
// Run by the browser, never by a page. Takes a language and, as further arguments,
// "continuous" and "interim". Writes one line per event to standard output, with parts
// separated by tabs: "start", "sound", "result", "error" and "end". Stops when a line
// saying "stop" arrives on standard input, and at once when that is closed.

import AVFoundation
import Foundation
import Speech

func say(_ parts: String...) {
    let clean = parts.map {
        $0.replacingOccurrences(of: "\t", with: " ").replacingOccurrences(of: "\n", with: " ")
    }
    print(clean.joined(separator: "\t"))
    fflush(stdout)
}

func fail(_ kind: String, _ message: String) -> Never {
    say("error", kind, message)
    say("end")
    exit(0)
}

final class Listener {
    private let recognizer: SFSpeechRecognizer
    private let engine = AVAudioEngine()
    private let request = SFSpeechAudioBufferRecognitionRequest()
    private let continuous: Bool
    private let interim: Bool
    private var task: SFSpeechRecognitionTask?
    private var silence: Timer?
    private var heard = false
    private var latest = ""

    init(_ recognizer: SFSpeechRecognizer, continuous: Bool, interim: Bool) {
        self.recognizer = recognizer
        self.continuous = continuous
        self.interim = interim
    }

    func start() {
        request.shouldReportPartialResults = true
        // What is said stays on this computer wherever it can be understood here.
        request.requiresOnDeviceRecognition = recognizer.supportsOnDeviceRecognition
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.channelCount > 0, format.sampleRate > 0 else {
            fail("audio-capture", "There is no microphone.")
        }
        input.installTap(onBus: 0, bufferSize: 1024, format: format) { [request] buffer, _ in
            request.append(buffer)
        }
        engine.prepare()
        do {
            try engine.start()
        } catch {
            fail("audio-capture", error.localizedDescription)
        }
        say("start")
        wait(8)
        task = recognizer.recognitionTask(with: request) { [weak self] result, error in
            DispatchQueue.main.async { self?.take(result, error) }
        }
    }

    private func take(_ result: SFSpeechRecognitionResult?, _ error: Error?) {
        if let result {
            let best = result.bestTranscription
            let sure = best.segments.map { Double($0.confidence) }
            let mean = sure.isEmpty ? 0 : sure.reduce(0, +) / Double(sure.count)
            if !heard && !best.formattedString.isEmpty {
                heard = true
                say("sound")
            }
            if result.isFinal {
                say("result", "final", String(mean), best.formattedString)
                finish()
            } else if best.formattedString != latest {
                latest = best.formattedString
                if interim { say("result", "interim", String(mean), latest) }
                wait(continuous ? 4 : 1.4)
            }
        } else if let error {
            // After being told to stop, hearing nothing is not a failure of its own.
            if !latest.isEmpty {
                say("result", "final", "0", latest)
            } else if (error as NSError).domain == "kAFAssistantErrorDomain" || !heard {
                say("error", "no-speech", "Nothing was heard.")
            } else {
                say("error", "network", error.localizedDescription)
            }
            finish()
        }
    }

    private func wait(_ seconds: Double) {
        silence?.invalidate()
        silence = Timer.scheduledTimer(withTimeInterval: seconds, repeats: false) { [weak self] _ in
            self?.stop()
        }
    }

    func stop() {
        silence?.invalidate()
        engine.stop()
        engine.inputNode.removeTap(onBus: 0)
        request.endAudio()
        // The last result follows; should it not, this is the end all the same.
        Timer.scheduledTimer(withTimeInterval: 3, repeats: false) { [weak self] _ in
            guard let self else { return }
            if !self.latest.isEmpty {
                say("result", "final", "0", self.latest)
            } else {
                say("error", "no-speech", "Nothing was heard.")
            }
            self.finish()
        }
    }

    private func finish() -> Never {
        engine.stop()
        task?.cancel()
        say("end")
        exit(0)
    }
}

let arguments = CommandLine.arguments.dropFirst()
let language = arguments.first ?? ""
let locale = language.isEmpty ? Locale.current : Locale(identifier: language)
var listener: Listener?

func begin() {
    guard let recognizer = SFSpeechRecognizer(locale: locale) else {
        fail("language-not-supported", "This language is not understood.")
    }
    guard recognizer.isAvailable else {
        fail("service-not-allowed", "Speech recognition is not available.")
    }
    let made = Listener(
        recognizer, continuous: arguments.contains("continuous"),
        interim: arguments.contains("interim"))
    listener = made
    made.start()
}

Thread.detachNewThread {
    while let line = readLine() {
        if line == "stop" { DispatchQueue.main.async { listener?.stop() } }
    }
    exit(0)
}

SFSpeechRecognizer.requestAuthorization { status in
    guard status == .authorized else {
        fail("not-allowed", "Speech recognition is not allowed in System Settings.")
    }
    AVCaptureDevice.requestAccess(for: .audio) { granted in
        guard granted else {
            fail("not-allowed", "The microphone is not allowed in System Settings.")
        }
        DispatchQueue.main.async { begin() }
    }
}

RunLoop.main.run()
