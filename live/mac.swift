import AppKit
import ApplicationServices

// Uses the application the way a person does: with its buttons, its fields, the mouse and the menus.
// usage: mac <step> <arguments>

let app = "io.github.umpty.twinecut"

struct Failed: Error, CustomStringConvertible {
  let description: String
  init(_ description: String) { self.description = description }
}

func wait(_ seconds: Double) { usleep(UInt32(seconds * 1_000_000)) }

func value(_ element: AXUIElement, _ name: String) -> AnyObject? {
  var found: AnyObject?
  return AXUIElementCopyAttributeValue(element, name as CFString, &found) == .success ? found : nil
}

func text(_ element: AXUIElement, _ name: String) -> String { value(element, name) as? String ?? "" }

func children(_ element: AXUIElement) -> [AXUIElement] {
  value(element, kAXChildrenAttribute) as? [AXUIElement] ?? []
}

func names(_ element: AXUIElement) -> [String] {
  [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute, kAXHelpAttribute].map { text(element, $0) }
}

func all(_ element: AXUIElement, _ depth: Int = 0) -> [AXUIElement] {
  depth > 40 ? [] : [element] + children(element).flatMap { all($0, depth + 1) }
}

func root(_ bundle: String = app) throws -> AXUIElement {
  guard let running = NSRunningApplication.runningApplications(withBundleIdentifier: bundle).first else {
    throw Failed("\(bundle) is not running")
  }
  let element = AXUIElementCreateApplication(running.processIdentifier)
  // A web view only builds its tree for somebody who asks.
  AXUIElementSetAttributeValue(element, "AXManualAccessibility" as CFString, kCFBooleanTrue)
  AXUIElementSetAttributeValue(element, "AXEnhancedUserInterface" as CFString, kCFBooleanTrue)
  return element
}

func windows() throws -> [AXUIElement] { value(try root(), kAXWindowsAttribute) as? [AXUIElement] ?? [] }

/// Puts the window in front, left of where the system shows its notifications.
func front() throws {
  for _ in 0..<40 where try windows().isEmpty { wait(0.25) }
  guard let window = try windows().first else { throw Failed("the application has no window") }
  var place = CGPoint(x: 10, y: 60)
  if let position = AXValueCreate(.cgPoint, &place) {
    AXUIElementSetAttributeValue(window, kAXPositionAttribute as CFString, position)
  }
  NSRunningApplication.runningApplications(withBundleIdentifier: app).first?.activate()
  AXUIElementPerformAction(window, kAXRaiseAction as CFString)
  wait(0.4)
}

/// Allows the pictures of the screen, which macOS asks for in the middle of the screen.
func allow() {
  for _ in 0..<20 {
    for running in NSWorkspace.shared.runningApplications {
      let element = AXUIElementCreateApplication(running.processIdentifier)
      AXUIElementSetMessagingTimeout(element, 1)
      for window in value(element, kAXWindowsAttribute) as? [AXUIElement] ?? [] {
        let parts = all(window)
        guard parts.contains(where: { names($0).contains { $0.contains("private window picker") } }) else { continue }
        for part in parts where text(part, kAXRoleAttribute) == kAXButtonRole && names(part).contains("Allow") {
          AXUIElementPerformAction(part, kAXPressAction as CFString)
          return
        }
      }
    }
    wait(0.5)
  }
  print("nobody asked for the screen")
}

func find(_ role: String, _ name: String) throws -> AXUIElement {
  for _ in 0..<32 {
    let found = try windows().flatMap { all($0) }.last {
      text($0, kAXRoleAttribute) == role && names($0).contains { $0 == name }
    }
    if let found { return found }
    wait(0.25)
  }
  throw Failed("there is no \(role) \(name)")
}

func frame(_ element: AXUIElement) throws -> CGRect {
  var place = CGPoint.zero
  var size = CGSize.zero
  guard let a = value(element, kAXPositionAttribute), let b = value(element, kAXSizeAttribute) else {
    throw Failed("it has no place on the screen")
  }
  AXValueGetValue(a as! AXValue, .cgPoint, &place)
  AXValueGetValue(b as! AXValue, .cgSize, &size)
  return CGRect(origin: place, size: size)
}

func middle(_ element: AXUIElement) throws -> CGPoint {
  let frame = try frame(element)
  return CGPoint(x: frame.midX, y: frame.midY)
}

func mouse(_ kind: CGEventType, _ point: CGPoint, clicks: Int64 = 1) {
  let event = CGEvent(mouseEventSource: nil, mouseType: kind, mouseCursorPosition: point, mouseButton: .left)
  event?.setIntegerValueField(.mouseEventClickState, value: clicks)
  event?.post(tap: .cghidEventTap)
  wait(0.05)
}

func click(_ point: CGPoint, times: Int64 = 1) {
  mouse(.mouseMoved, point)
  for click in 1...times {
    mouse(.leftMouseDown, point, clicks: click)
    mouse(.leftMouseUp, point, clicks: click)
  }
  wait(0.4)
}

func events(_ line: String) {
  var error: NSDictionary?
  NSAppleScript(source: "tell application \"System Events\" to \(line)")?.executeAndReturnError(&error)
  if let error { print("System Events: \(error)") }
}

func key(_ code: Int, _ held: String = "") {
  events("key code \(code)" + (held.isEmpty ? "" : " using {\(held)}"))
  wait(0.1)
}

func type(_ words: String) {
  events("keystroke \"\(words)\"")
  wait(0.4)
}

func press(_ name: String) throws {
  let button = try find(kAXButtonRole, name)
  if (value(button, kAXEnabledAttribute) as? Bool) == false { throw Failed("\(name) cannot be pressed") }
  click(try middle(button))
}

/// Chooses a file or folder in the panel of the system.
func choose(_ path: String) {
  wait(1.5)
  key(5, "command down, shift down")
  wait(1)
  type(path)
  wait(0.7)
  key(36)
  wait(1.2)
  key(36)
  wait(1)
}

func finder(_ script: String) throws -> NSAppleEventDescriptor {
  var error: NSDictionary?
  let result = NSAppleScript(source: "tell application \"Finder\"\n\(script)\nend tell")?.executeAndReturnError(&error)
  guard let result, error == nil else { throw Failed("Finder: \(error ?? [:])") }
  return result
}

/// Shows one file in Finder, alone in its window, and tells where its icon is.
func show(_ path: String) throws -> CGPoint {
  let folder = (path as NSString).deletingLastPathComponent
  let name = (path as NSString).lastPathComponent
  _ = try finder("""
    activate
    close every window
    set shown to make new Finder window to (POSIX file "\(folder)" as alias)
    set toolbar visible of shown to false
    set current view of shown to icon view
    set icon size of icon view options of shown to 64
    set arrangement of icon view options of shown to not arranged
    set bounds of shown to {40, 60, 440, 400}
    set position of item "\(name)" of folder (POSIX file "\(folder)" as alias) to {120, 90}
    select item "\(name)" of folder (POSIX file "\(folder)" as alias)
  """)
  wait(1.5)
  let title = name
  let items = value(try root("com.apple.finder"), kAXWindowsAttribute) as? [AXUIElement] ?? []
  let icon = items.flatMap { all($0) }.first {
    [kAXImageRole, kAXStaticTextRole, kAXTextFieldRole].contains(text($0, kAXRoleAttribute))
      && names($0).contains { $0 == title }
  }
  guard let icon else { throw Failed("Finder does not show \(name)") }
  let place = try frame(icon)
  return CGPoint(x: place.midX, y: text(icon, kAXRoleAttribute) == kAXImageRole ? place.midY : place.minY - 25)
}

func drag(_ path: String) throws {
  let from = try show(path)
  guard let window = try windows().first else { throw Failed("the application has no window") }
  // Beside the window of Finder.
  var place = CGPoint(x: 480, y: 200)
  if let position = AXValueCreate(.cgPoint, &place) {
    AXUIElementSetAttributeValue(window, kAXPositionAttribute as CFString, position)
  }
  AXUIElementPerformAction(window, kAXRaiseAction as CFString)
  wait(0.7)
  let area = try frame(window)
  let to = CGPoint(x: area.midX, y: area.maxY - 60)
  mouse(.mouseMoved, from)
  wait(0.3)
  mouse(.leftMouseDown, from)
  wait(0.4)
  for step in 1...30 {
    let part = CGFloat(step) / 30
    mouse(.leftMouseDragged, CGPoint(x: from.x + (to.x - from.x) * part, y: from.y + (to.y - from.y) * part))
  }
  wait(0.6)
  mouse(.leftMouseUp, to)
  wait(1.5)
}

/// Finder > Services > Pack with twinecut, for what is selected.
func service(_ path: String) throws {
  _ = try show(path)
  let finder = try root("com.apple.finder")
  guard let bar = value(finder, kAXMenuBarAttribute) else { throw Failed("Finder has no menu bar") }
  func item(_ parent: AXUIElement, _ name: String) -> AXUIElement? {
    all(parent).first { text($0, kAXRoleAttribute).hasPrefix("AXMenu") && text($0, kAXTitleAttribute) == name }
  }
  guard let menu = children(bar as! AXUIElement).first(where: { text($0, kAXTitleAttribute) == "Finder" }) else {
    throw Failed("there is no menu Finder")
  }
  AXUIElementPerformAction(menu, kAXPressAction as CFString)
  wait(1)
  guard let services = item(menu, "Services") else { throw Failed("there is no menu Services") }
  click(try middle(services))
  wait(2)
  guard let entry = item(services, "Pack with twinecut") else {
    let known = all(services).map { text($0, kAXTitleAttribute) }.filter { !$0.isEmpty }
    key(53)
    key(53)
    throw Failed("Services only has \(known)")
  }
  click(try middle(entry))
  wait(2)
}

let arguments = CommandLine.arguments
do {
  let what = arguments.count > 2 ? arguments[2] : ""
  switch arguments.count > 1 ? arguments[1] : "" {
  case "allow": allow()
  case "front": try front()
  case "press": try press(what)
  case "see":
    for _ in 0..<60 {
      if try windows().flatMap({ all($0) }).contains(where: { names($0).contains { $0.contains(what) } }) { exit(0) }
      wait(0.25)
    }
    throw Failed("nothing says \(what)")
  case "check": click(try middle(try find(kAXCheckBoxRole, what)))
  case "row": click(try middle(try find(kAXStaticTextRole, what)), times: arguments.count > 3 ? 2 : 1)
  case "fill":
    click(try middle(try find(kAXTextFieldRole, what)))
    key(0, "command down")
    type(arguments[3])
  case "select":
    let list = try find(kAXPopUpButtonRole, what)
    click(try middle(list))
    type(arguments[3])
    key(36)
    wait(0.5)
  case "choose": choose(what)
  case "drag": try drag(what)
  case "service": try service(what)
  case "trusted": if !AXIsProcessTrusted() { exit(1) }
  case "tree":
    for element in try windows().flatMap({ all($0) }) {
      print(text(element, kAXRoleAttribute), names(element).filter { !$0.isEmpty })
    }
  default: throw Failed("unknown step")
  }
} catch {
  FileHandle.standardError.write(Data("\(arguments.dropFirst().joined(separator: " ")): \(error)\n".utf8))
  exit(1)
}
