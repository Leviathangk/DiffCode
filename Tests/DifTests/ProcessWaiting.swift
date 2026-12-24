import Foundation

extension Process {
    /// Waits for it to end. `waitUntilExit` runs the run loop meanwhile, and on the main thread that often takes some fifty
    /// milliseconds longer than the command does: a second for a test that makes a repository.
    func waitToEnd() {
        while isRunning { usleep(300) }
    }
}
