import UserNotifications

class NotificationService: UNNotificationServiceExtension {
  override func didReceive(
    _ request: UNNotificationRequest,
    withContentHandler contentHandler: @escaping (UNNotificationContent) -> Void
  ) {
    guard let content = request.content.mutableCopy() as? UNMutableNotificationContent,
      let (key, push) = PushCrypto.read(request.content.userInfo)
    else { return contentHandler(request.content) }
    content.title = push.title
    content.body = push.body
    if let badge = push.badge { content.badge = NSNumber(value: badge) }
    if let group = push.group { content.threadIdentifier = group }
    content.userInfo = ["server": key.server, "path": push.path]
    contentHandler(content)
  }
}
