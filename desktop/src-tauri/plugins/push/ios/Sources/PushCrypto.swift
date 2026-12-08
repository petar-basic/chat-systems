import CryptoKit
import Foundation
import Security

enum PushCrypto {
  static func base64url(_ data: Data) -> String {
    data.base64EncodedString()
      .replacingOccurrences(of: "+", with: "-")
      .replacingOccurrences(of: "/", with: "_")
      .replacingOccurrences(of: "=", with: "")
  }

  static func data(base64url value: String) -> Data? {
    var text = value.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
    while text.count % 4 != 0 { text += "=" }
    return Data(base64Encoded: text)
  }

  static func random(_ count: Int) -> Data {
    var bytes = [UInt8](repeating: 0, count: count)
    _ = SecRandomCopyBytes(kSecRandomDefault, count, &bytes)
    return Data(bytes)
  }

  static func newKey(server: String) -> PushKey {
    let key = P256.KeyAgreement.PrivateKey()
    return PushKey(
      keyId: base64url(random(12)),
      server: server,
      privateKey: base64url(key.rawRepresentation),
      publicKey: base64url(key.publicKey.x963Representation),
      auth: base64url(random(16)))
  }

  private static func label(_ text: String) -> Data {
    Data(text.utf8) + Data([0])
  }

  static func open(_ sealed: String, with key: PushKey) -> Data? {
    guard let raw = data(base64url: sealed), raw.count > 21,
      let privateRaw = data(base64url: key.privateKey),
      let auth = data(base64url: key.auth),
      let ownPublic = data(base64url: key.publicKey)
    else { return nil }
    let bytes = [UInt8](raw)
    let salt = Data(bytes[0..<16])
    let idLength = Int(bytes[20])
    guard bytes.count > 21 + idLength + 16 else { return nil }
    let senderPublic = Data(bytes[21..<(21 + idLength)])
    let record = Data(bytes[(21 + idLength)...])
    do {
      let privateKey = try P256.KeyAgreement.PrivateKey(rawRepresentation: privateRaw)
      let sender = try P256.KeyAgreement.PublicKey(x963Representation: senderPublic)
      let shared = try privateKey.sharedSecretFromKeyAgreement(with: sender)
      let ikm = shared.hkdfDerivedSymmetricKey(
        using: SHA256.self, salt: auth,
        sharedInfo: label("WebPush: info") + ownPublic + senderPublic,
        outputByteCount: 32)
      let contentKey = HKDF<SHA256>.deriveKey(
        inputKeyMaterial: ikm, salt: salt, info: label("Content-Encoding: aes128gcm"),
        outputByteCount: 16)
      let nonce = HKDF<SHA256>.deriveKey(
        inputKeyMaterial: ikm, salt: salt, info: label("Content-Encoding: nonce"),
        outputByteCount: 12
      ).withUnsafeBytes { Data($0) }
      let box = try AES.GCM.SealedBox(
        nonce: AES.GCM.Nonce(data: nonce), ciphertext: record.dropLast(16), tag: record.suffix(16))
      let padded = [UInt8](try AES.GCM.open(box, using: contentKey))
      guard let end = padded.lastIndex(where: { $0 != 0 }), padded[end] == 2 else { return nil }
      return Data(padded[..<end])
    } catch {
      return nil
    }
  }

  static func read(_ info: [AnyHashable: Any]) -> (PushKey, PhonePush)? {
    guard let keyId = info["k"] as? String, let sealed = info["e"] as? String,
      let key = PushKeychain.key(id: keyId),
      let plain = open(sealed, with: key),
      let push = try? JSONDecoder().decode(PhonePush.self, from: plain)
    else { return nil }
    return (key, push)
  }
}
