import Foundation
import Security

struct PushKey: Codable {
  let keyId: String
  let server: String
  let privateKey: String
  let publicKey: String
  let auth: String
}

struct Ring: Codable {
  let huddleId: String
  let workspaceId: String
  let fromUserId: String?

  enum CodingKeys: String, CodingKey {
    case huddleId = "huddle_id"
    case workspaceId = "workspace_id"
    case fromUserId = "from_user_id"
  }
}

struct PhonePush: Decodable {
  let title: String
  let body: String
  let path: String
  let badge: Int?
  let group: String?
  let huddle: Ring?
}

struct Opened: Codable {
  let server: String
  let path: String
  let huddle: Ring?
}

enum PushKeychain {
  private static let service = "com.chatsystems.mobile.push"
  private static let account = "keys"

  private static var group: String? {
    guard let group = Bundle.main.object(forInfoDictionaryKey: "PushKeychainGroup") as? String,
      !group.isEmpty, !group.hasPrefix("$(")
    else { return nil }
    return group
  }

  private static func query() -> [String: Any] {
    var query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: service,
      kSecAttrAccount as String: account,
    ]
    if let group { query[kSecAttrAccessGroup as String] = group }
    return query
  }

  static func all() -> [PushKey] {
    var search = query()
    search[kSecReturnData as String] = true
    search[kSecMatchLimit as String] = kSecMatchLimitOne
    var found: CFTypeRef?
    guard SecItemCopyMatching(search as CFDictionary, &found) == errSecSuccess,
      let data = found as? Data
    else { return [] }
    return (try? JSONDecoder().decode([PushKey].self, from: data)) ?? []
  }

  static func key(id: String) -> PushKey? {
    all().first { $0.keyId == id }
  }

  static func save(_ keys: [PushKey]) -> Bool {
    guard let data = try? JSONEncoder().encode(keys) else { return false }
    let values: [String: Any] = [
      kSecValueData as String: data,
      kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
    ]
    let status = SecItemUpdate(query() as CFDictionary, values as CFDictionary)
    if status != errSecItemNotFound { return status == errSecSuccess }
    let added = query().merging(values) { _, new in new }
    return SecItemAdd(added as CFDictionary, nil) == errSecSuccess
  }
}
