import CallKit
import ObjectiveC
import PushKit
import SwiftRs
import Tauri
import UIKit
import UserNotifications
import WebKit

struct ServerArgs: Decodable {
  let server: String
}

struct Registration: Encodable {
  let platform = "ios"
  let token: String
  let voipToken: String?
  let keyId: String
  let p256dh: String
  let auth: String
}

struct Forgotten: Encodable {
  let token: String?
}

class PushPlugin: Plugin, PKPushRegistryDelegate, CXProviderDelegate,
  UNUserNotificationCenterDelegate
{
  private static let ringSeconds = 45.0
  private static let voipWait = 3.0
  private static let tokenWait = 20.0

  static weak var shared: PushPlugin?
  private var waiting: [(String?) -> Void] = []
  private var apnsToken: String?
  private var voipToken: String?
  private var voipWaiting: [() -> Void] = []
  private var registry: PKPushRegistry?
  private var previousDelegate: UNUserNotificationCenterDelegate?
  private var pending: Opened?
  private var rings: [UUID: Opened] = [:]
  private let calls = CXCallController()
  private lazy var provider: CXProvider = {
    let configuration = CXProviderConfiguration()
    configuration.supportsVideo = false
    configuration.maximumCallGroups = 1
    configuration.maximumCallsPerCallGroup = 1
    configuration.supportedHandleTypes = [.generic]
    let provider = CXProvider(configuration: configuration)
    provider.setDelegate(self, queue: nil)
    return provider
  }()

  override func load(webview: WKWebView) {
    PushPlugin.shared = self
    hookAppDelegate()
    claimNotificationDelegate()
    let registry = PKPushRegistry(queue: .main)
    registry.delegate = self
    registry.desiredPushTypes = [.voIP]
    self.registry = registry
  }

  private func claimNotificationDelegate() {
    let center = UNUserNotificationCenter.current()
    if center.delegate === self { return }
    previousDelegate = center.delegate
    center.delegate = self
  }

  @objc public func register(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(ServerArgs.self)
    claimNotificationDelegate()
    UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge]) {
      granted, _ in
      DispatchQueue.main.async {
        guard granted else { return invoke.resolve() }
        self.whenToken { token in
          guard let token, let key = self.key(for: args.server) else { return invoke.resolve() }
          self.whenVoipToken {
            invoke.resolve(
              Registration(
                token: token, voipToken: self.voipToken, keyId: key.keyId, p256dh: key.publicKey,
                auth: key.auth))
          }
        }
      }
    }
  }

  @objc public func forget(_ invoke: Invoke) throws {
    let args = try invoke.parseArgs(ServerArgs.self)
    _ = PushKeychain.save(PushKeychain.all().filter { $0.server != args.server })
    invoke.resolve(Forgotten(token: apnsToken))
  }

  @objc public func takeOpened(_ invoke: Invoke) {
    let opened = pending
    pending = nil
    if let opened { invoke.resolve(opened) } else { invoke.resolve() }
  }

  private func key(for server: String) -> PushKey? {
    let keys = PushKeychain.all()
    if let existing = keys.first(where: { $0.server == server }) { return existing }
    let key = PushCrypto.newKey(server: server)
    return PushKeychain.save(keys + [key]) ? key : nil
  }

  private func whenToken(_ done: @escaping (String?) -> Void) {
    if let apnsToken { return done(apnsToken) }
    waiting.append(done)
    guard waiting.count == 1 else { return }
    UIApplication.shared.registerForRemoteNotifications()
    DispatchQueue.main.asyncAfter(deadline: .now() + Self.tokenWait) { self.settle(nil) }
  }

  private func whenVoipToken(_ done: @escaping () -> Void) {
    if voipToken != nil { return done() }
    voipWaiting.append(done)
    DispatchQueue.main.asyncAfter(deadline: .now() + Self.voipWait) { self.settleVoip() }
  }

  private func settle(_ token: String?) {
    let done = waiting
    waiting = []
    done.forEach { $0(token) }
  }

  private func settleVoip() {
    let done = voipWaiting
    voipWaiting = []
    done.forEach { $0() }
  }

  private static func hex(_ data: Data) -> String {
    data.map { String(format: "%02x", $0) }.joined()
  }

  func didRegister(_ deviceToken: Data) {
    apnsToken = Self.hex(deviceToken)
    settle(apnsToken)
  }

  func didFail(_ error: Error) {
    settle(nil)
  }

  private func deliver(_ opened: Opened) {
    pending = opened
    try? trigger("opened", data: opened)
  }

  func pushRegistry(
    _ registry: PKPushRegistry, didUpdate pushCredentials: PKPushCredentials, for type: PKPushType
  ) {
    voipToken = Self.hex(pushCredentials.token)
    settleVoip()
  }

  func pushRegistry(
    _ registry: PKPushRegistry, didInvalidatePushTokenFor type: PKPushType
  ) {
    voipToken = nil
  }

  func pushRegistry(
    _ registry: PKPushRegistry, didReceiveIncomingPushWith payload: PKPushPayload,
    for type: PKPushType, completion: @escaping () -> Void
  ) {
    let read = PushCrypto.read(payload.dictionaryPayload)
    let call = UUID()
    let caller = read?.1.title ?? "Chat Systems"
    if let (key, push) = read, let huddle = push.huddle {
      rings[call] = Opened(server: key.server, path: push.path, huddle: huddle)
    }
    let update = CXCallUpdate()
    update.remoteHandle = CXHandle(type: .generic, value: caller)
    update.localizedCallerName = caller
    update.hasVideo = false
    provider.reportNewIncomingCall(with: call, update: update) { error in
      if error == nil {
        if self.rings[call] == nil {
          self.provider.reportCall(with: call, endedAt: nil, reason: .failed)
        } else {
          DispatchQueue.main.asyncAfter(deadline: .now() + Self.ringSeconds) {
            if self.rings.removeValue(forKey: call) != nil {
              self.provider.reportCall(with: call, endedAt: nil, reason: .unanswered)
            }
          }
        }
      } else {
        self.rings.removeValue(forKey: call)
      }
      completion()
    }
  }

  func providerDidReset(_ provider: CXProvider) {
    rings.removeAll()
  }

  func provider(_ provider: CXProvider, perform action: CXAnswerCallAction) {
    if let opened = rings.removeValue(forKey: action.callUUID) { deliver(opened) }
    action.fulfill()
    let call = action.callUUID
    DispatchQueue.main.asyncAfter(deadline: .now() + 1) {
      self.calls.request(CXTransaction(action: CXEndCallAction(call: call))) { _ in }
    }
  }

  func provider(_ provider: CXProvider, perform action: CXEndCallAction) {
    rings.removeValue(forKey: action.callUUID)
    action.fulfill()
  }

  func userNotificationCenter(
    _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
    withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
  ) {
    let forwarded: Void? = previousDelegate?.userNotificationCenter?(
      center, willPresent: notification, withCompletionHandler: completionHandler)
    if forwarded == nil { completionHandler([]) }
  }

  func userNotificationCenter(
    _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
    withCompletionHandler completionHandler: @escaping () -> Void
  ) {
    let info = response.notification.request.content.userInfo
    if let server = info["server"] as? String, let path = info["path"] as? String {
      if response.actionIdentifier == UNNotificationDefaultActionIdentifier {
        deliver(Opened(server: server, path: path, huddle: nil))
      }
      return completionHandler()
    }
    let forwarded: Void? = previousDelegate?.userNotificationCenter?(
      center, didReceive: response, withCompletionHandler: completionHandler)
    if forwarded == nil { completionHandler() }
  }

  private func hookAppDelegate() {
    guard let delegate = UIApplication.shared.delegate, let type = object_getClass(delegate) else {
      return
    }
    let registered: @convention(block) (AnyObject, UIApplication, Data) -> Void = { _, _, token in
      PushPlugin.shared?.didRegister(token)
    }
    let failed: @convention(block) (AnyObject, UIApplication, NSError) -> Void = { _, _, error in
      PushPlugin.shared?.didFail(error)
    }
    class_addMethod(
      type,
      #selector(
        UIApplicationDelegate.application(_:didRegisterForRemoteNotificationsWithDeviceToken:)),
      imp_implementationWithBlock(registered), "v@:@@")
    class_addMethod(
      type,
      #selector(UIApplicationDelegate.application(_:didFailToRegisterForRemoteNotificationsWithError:)),
      imp_implementationWithBlock(failed), "v@:@@")
  }
}

@_cdecl("init_plugin_push")
public func initPlugin() -> Plugin {
  return PushPlugin()
}
