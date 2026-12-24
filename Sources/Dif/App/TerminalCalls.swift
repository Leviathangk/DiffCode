import Foundation

/// Finds the notifications programs ask a terminal for (#190): `ESC ] 9 ; text`, and `ESC ] 777 ; notify ; title ; text`.
/// Coding agents and their plug-ins send them when they are done, or need an answer.
struct TerminalMessages {
    /// What is kept of one: no notification shows more.
    static let longest = 200
    private static let room = 1024

    private enum State { case text, escape, command, commandEscape }
    private var state = State.text
    private var command: [UInt8] = []

    /// Reads a piece of output, which may begin or end in the middle of a sequence. Returns what was to be said in it.
    mutating func read(_ bytes: ArraySlice<UInt8>) -> [String] {
        var said: [String] = []
        var index = bytes.startIndex
        while index < bytes.endIndex {
            if state == .text {
                guard let escape = bytes[index...].firstIndex(of: 0x1B) else { break }
                state = .escape
                index = escape + 1
                continue
            }
            let byte = bytes[index]
            index += 1
            switch (state, byte) {
            case (.command, 0x07), (.commandEscape, UInt8(ascii: "\\")):
                state = .text
                if let message = Self.message(command) { said.append(message) }
            case (.command, 0x1B):
                state = .commandEscape
            case (.command, 0x18), (.command, 0x1A):
                state = .text
            case (.command, _):
                if command.count < Self.room { command.append(byte) }
            case (_, UInt8(ascii: "]")):
                state = .command
                command.removeAll(keepingCapacity: true)
            case (_, 0x1B):
                state = .escape
            default:
                state = .text
            }
        }
        return said
    }

    private static func message(_ command: [UInt8]) -> String? {
        let text = String(decoding: command, as: UTF8.self)
        if text.hasPrefix("9;") {
            let said = text.dropFirst(2)
            // The progress of something, the folder and the like have this number as well, and one of their own after it.
            let number = said.prefix { $0.isASCII && $0.isNumber }
            let rest = said.dropFirst(number.count)
            if (1...2).contains(number.count), rest.isEmpty || rest.hasPrefix(";") { return nil }
            return clean(said)
        }
        guard text.hasPrefix("777;notify;") else { return nil }
        let parts = text.dropFirst(11).split(separator: ";", maxSplits: 1, omittingEmptySubsequences: false)
        return clean(parts.compactMap(clean).joined(separator: ": "))
    }

    /// One line without control characters, cut to what a notification shows; nil when nothing is left.
    static func clean(_ text: some StringProtocol) -> String? {
        let plain = String(text.unicodeScalars.map { $0.properties.generalCategory == .control ? " " : Character($0) })
            .trimmingCharacters(in: .whitespaces)
        guard !plain.isEmpty else { return nil }
        return plain.count > longest ? plain.prefix(longest - 1) + "…" : plain
    }
}

/// Follows a program that stays in a terminal's foreground, an agent say, and says when it calls for the user (#190): it
/// asks by itself, with a bell or a notification, or it has stopped after a while of work and waits.
struct CallWatch {
    /// Quiet this long, it has stopped.
    static let stopped: TimeInterval = 5

    /// The work under way: when its output began, and the last of it.
    private var began: TimeInterval?
    private var last = -TimeInterval.infinity
    /// Told since the user last looked.
    private var isTold = false

    /// It printed something, and it is not known yet whether it has stopped.
    var isOpen: Bool { began != nil }

    /// It printed something of its own.
    mutating func printed(at time: TimeInterval) {
        if began == nil { began = time }
        last = time
    }

    /// The user looks at the terminal, or types in it. If it has stopped by now, that is seen as well.
    mutating func saw(at time: TimeInterval) {
        isTold = false
        if time - last >= TerminalActivity.quiet { began = nil }
    }

    /// The program is over: how it ended is another watch's.
    mutating func forget() { began = nil }

    /// It asks for the user, who is not looking. True when that is to be told: once, until the user has looked or it has
    /// worked for a while again.
    mutating func called() -> Bool {
        guard !isTold || began.map({ last - $0 >= CommandWatch.least }) == true else { return false }
        (began, isTold) = (nil, true)
        return true
    }

    /// Asked now and then. How long it worked, once, when it has stopped with nobody looking; `waits`: it takes what is
    /// typed, which a build that is silent for a while does not.
    mutating func hasStopped(waits: Bool, at time: TimeInterval) -> TimeInterval? {
        guard let began, time - last >= Self.stopped else { return nil }
        self.began = nil
        guard waits, last - began >= CommandWatch.least else { return nil }
        isTold = true
        return last - began
    }
}
