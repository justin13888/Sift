import Foundation
import Security

/// The probe half of `mise run keychain-access-probe`: does a credential item belong to the
/// signed bundle that made it, rather than to a path or a bundle identifier?
///
/// NFR-23 keeps credentials in the data-protection keychain under the team access group
/// D-45 names (`Sift.entitlements`). The platform admits a process to that group only when its
/// signature carries the group in a profile-authorised entitlement, so the claim under test is
/// that a binary with the **same bytes** but a different signature is refused. The task runs
/// this mode three times — write and read from the exported Developer ID bundle, then read from
/// an ad-hoc re-signed copy that claims nothing — and judges the exit statuses.
///
/// The item is the probe's own (a service no credential uses), so the run touches nothing a real
/// account holds, and `delete` removes it afterwards.
enum KeychainProbe {
    static let flag = "--probe-keychain"

    /// Exit statuses the task reads. `refused` is the expected answer for the re-signed copy.
    static let found: Int32 = 0
    static let failed: Int32 = 1
    static let refused: Int32 = 2

    private static let service = "net.justinchung.sift.keychain-access-probe"
    private static let account = "keychain-access-probe"
    private static let secret = "sift-keychain-access-probe"
    private static let group = "854G577S2Y.net.justinchung.sift"

    private static func base() -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecUseDataProtectionKeychain as String: true,
            kSecAttrSynchronizable as String: false,
        ]
    }

    static func run(arguments: [String]) -> Int32 {
        let sandboxed = ProcessInfo.processInfo.environment["APP_SANDBOX_CONTAINER_ID"] != nil
        print("keychain: sandboxed \(sandboxed)")
        switch arguments.first {
        case "write": return write()
        case "read": return read()
        case "delete": return delete()
        default:
            print("keychain: expected write, read or delete")
            return failed
        }
    }

    /// Into the team group, named explicitly, as the credential store writes.
    private static func write() -> Int32 {
        var query = base()
        query[kSecAttrAccessGroup as String] = group
        SecItemDelete(query as CFDictionary)
        query[kSecValueData as String] = Data(secret.utf8)
        query[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlock
        let status = SecItemAdd(query as CFDictionary, nil)
        print("keychain: write \(describe(status))")
        return status == errSecSuccess ? found : failed
    }

    /// With **no** access group named: the widest query a process can make, which searches
    /// every group its signature admits it to. A copy that is refused here is refused however
    /// it asks.
    private static func read() -> Int32 {
        var query = base()
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        print("keychain: read \(describe(status))")
        switch status {
        case errSecSuccess:
            guard let data = result as? Data, String(decoding: data, as: UTF8.self) == secret
            else {
                print("keychain: read returned something other than what was written")
                return failed
            }
            return found
        case errSecItemNotFound, errSecMissingEntitlement, errSecInteractionNotAllowed,
            errSecAuthFailed:
            return refused
        default:
            return failed
        }
    }

    private static func delete() -> Int32 {
        var query = base()
        query[kSecAttrAccessGroup as String] = group
        let status = SecItemDelete(query as CFDictionary)
        print("keychain: delete \(describe(status))")
        return status == errSecSuccess || status == errSecItemNotFound ? found : failed
    }

    private static func describe(_ status: OSStatus) -> String {
        let message = SecCopyErrorMessageString(status, nil) as String? ?? "unknown"
        return "\(status) (\(message))"
    }
}
