import Foundation

/// `nonisolated` porque o macOS entrega cada item arrastado fora da main thread. Sem isso o compilador só
/// avisa, e esse aviso não vira erro.
nonisolated final class DropCollector: @unchecked Sendable {
    private let lock = NSLock()
    private var remaining: Int
    private var urls: [URL] = []
    private var failures: [String] = []

    init(count: Int) { remaining = count }

    func finish(url: URL?, failure: String?) -> (urls: [URL], failure: String?)? {
        lock.lock()
        defer { lock.unlock() }
        if let url { urls.append(url) }
        if let failure { failures.append(failure) }
        remaining -= 1
        guard remaining == 0 else { return nil }
        return (urls, urls.isEmpty ? failures.first : nil)
    }
}
