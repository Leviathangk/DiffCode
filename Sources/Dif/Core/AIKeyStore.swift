import Foundation
import Security

/// A key as the user typed it. It does not print: describing, dumping or interpolating it shows dots.
struct APIKey: Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    /// The key itself, for the request and the Keychain only.
    let text: String

    /// Nil for an empty one.
    init?(_ text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        self.text = trimmed
    }

    var description: String { "•••" }
    var debugDescription: String { "•••" }
    var customMirror: Mirror { Mirror(self, children: [:]) }

    /// Why `text` cannot be a key: it goes on one line of the request, so it is visible ASCII without spaces.
    static func problem(_ text: String) -> String? {
        text.trimmingCharacters(in: .whitespacesAndNewlines).unicodeScalars.allSatisfy { (0x21...0x7E).contains($0.value) }
            ? nil : L("A key has no spaces and only plain letters, digits and signs", "密钥里不能有空格或中文等字符")
    }
}

/// Keeps the AI service's key. Keys are told apart by `AIEndpoint.account`. The Keychain may stop to ask the user, so
/// these run off the main thread.
protocol AIKeyStore: Sendable {
    func read(_ account: String) throws -> APIKey?
    func save(_ key: APIKey, for account: String) throws
    /// Nothing to delete is fine.
    func delete(_ account: String) throws
}

/// The user's login keychain.
struct KeychainKeys: AIKeyStore {
    /// The items' service name.
    var service: String

    /// The app's own. A build that runs outside an app bundle (tests, the developer's harness) keeps keys in memory
    /// only, so it never touches the user's Keychain.
    static let standard: any AIKeyStore = Bundle.main.bundlePath.hasSuffix(".app")
        ? KeychainKeys(service: (Bundle.main.bundleIdentifier ?? "DiffCode") + ".ai") : MemoryKeys()

    private func query(_ account: String) -> [CFString: Any] {
        [kSecClass: kSecClassGenericPassword, kSecAttrService: service, kSecAttrAccount: account]
    }

    func read(_ account: String) throws -> APIKey? {
        var query = query(account)
        query[kSecReturnData] = true
        var found: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &found)
        if status == errSecItemNotFound { return nil }
        try check(status)
        return (found as? Data).flatMap { String(data: $0, encoding: .utf8) }.flatMap(APIKey.init)
    }

    func save(_ key: APIKey, for account: String) throws {
        let data = Data(key.text.utf8)
        let status = SecItemUpdate(query(account) as CFDictionary, [kSecValueData: data] as CFDictionary)
        guard status == errSecItemNotFound else { return try check(status) }
        var item = query(account)
        item[kSecValueData] = data
        item[kSecAttrLabel] = "DiffCode AI (\(account))"
        try check(SecItemAdd(item as CFDictionary, nil))
    }

    func delete(_ account: String) throws {
        let status = SecItemDelete(query(account) as CFDictionary)
        if status != errSecItemNotFound { try check(status) }
    }

    private func check(_ status: OSStatus) throws {
        guard status != errSecSuccess else { return }
        throw AICommand.Failure(message: SecCopyErrorMessageString(status, nil) as String? ?? "Keychain \(status)")
    }
}

/// Keys kept for as long as the app runs.
final class MemoryKeys: AIKeyStore, @unchecked Sendable {
    private let lock = NSLock()
    private var keys: [String: APIKey] = [:]

    func read(_ account: String) -> APIKey? { lock.withLock { keys[account] } }
    func save(_ key: APIKey, for account: String) { lock.withLock { keys[account] = key } }
    func delete(_ account: String) { lock.withLock { _ = keys.removeValue(forKey: account) } }
}
