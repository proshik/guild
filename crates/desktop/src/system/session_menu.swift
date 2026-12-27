import AppKit
import Security

private typealias Object = [String: Any]
private let args = CommandLine.arguments
guard args.count == 4, UUID(uuidString: args[1]) != nil,
      let parent = Int32(args[3]), parent == getppid(),
      fcntl(0, F_SETFD, FD_CLOEXEC) == 0 else { exit(1) }
#if !MENU_PREVIEW && !MENU_CONTROL_TEST
guard let session = CGSessionCopyCurrentDictionary() as? Object,
      session[kCGSessionLoginDoneKey as String] as? Bool == true else { exit(77) }
#endif
private let boot = args[1]
#if MENU_PREVIEW
private let state = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
#else
private let state = URL(fileURLWithPath: args[2], isDirectory: true)
#endif
private let control = DispatchQueue(label: "guild.menu.control")
private let owner = DispatchSource.makeProcessSource(identifier: parent, eventMask: .exit, queue: .main)
private let stream = FileHandle(fileDescriptor: 0, closeOnDealloc: false)
private let disconnect = DispatchSource.makeReadSource(fileDescriptor: 0, queue: control)
private var sequence = 0
private var russian = false
private func tr(_ en: String, _ ru: String) -> String { russian ? ru : en }

private func request(_ op: String, _ params: Object = [:]) throws -> Object {
    sequence += 1
    var message = params
    message["boot"] = boot
    message["seq"] = sequence
    message["op"] = op
    var bytes = try JSONSerialization.data(withJSONObject: message)
    bytes.append(10)
    try stream.write(contentsOf: bytes)
    var reply = Data()
    var buffer = [UInt8](repeating: 0, count: 8192)
    // FileHandle can wait for the entire buffer on a persistent socket. Only LF ends a reply.
    while reply.last != 10 {
        let count = Darwin.recv(stream.fileDescriptor, &buffer, buffer.count, 0)
        if count < 0 && errno == EINTR { continue }
        guard count > 0 else { throw CocoaError(.fileReadUnknown) }
        let part = buffer.prefix(count)
        let framedSize = reply.count + count + (part.last == 10 ? 0 : 1)
        guard framedSize <= 256 * 1024, !part.dropLast().contains(10) else {
            // One request is outstanding. A trailing fragment cannot belong to the next reply.
            shutdown(stream.fileDescriptor, SHUT_RDWR)
            throw CocoaError(.fileReadCorruptFile)
        }
        reply.append(contentsOf: part)
    }
    guard let result = try JSONSerialization.jsonObject(with: reply) as? Object else {
        throw CocoaError(.fileReadCorruptFile)
    }
    return result
}

private func openGuild() throws {
    let response = try request("open")
    guard let token = response["token"] as? String, UUID(uuidString: token) != nil else {
        throw CocoaError(.executableNotLoadable)
    }
    if response["status"] as? String == "launch" {
        let dir = URL(fileURLWithPath: args[0]).resolvingSymlinksInPath().deletingLastPathComponent()
        let desktop = dir.appendingPathComponent("guild-desktop")
        guard desktop.resolvingSymlinksInPath().path == desktop.path,
              let code = verifiedCode(desktop), SecStaticCodeCheckValidity(code, [], nil) == errSecSuccess else {
            throw CocoaError(.executableNotLoadable)
        }
        let process = Process()
        process.executableURL = desktop
        process.currentDirectoryURL = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
        process.arguments = ["--guild-open"]
        var environment = ProcessInfo.processInfo.environment
        environment["GUILD_STATE_DIR"] = state.path
        process.environment = environment
        let pipe = Pipe()
        process.standardInput = pipe
        try process.run()
        try pipe.fileHandleForWriting.write(contentsOf: Data((boot + token).utf8))
        try pipe.fileHandleForWriting.close()
    } else if response["status"] as? String != "activate" { throw CocoaError(.executableNotLoadable) }
    let until = ProcessInfo.processInfo.systemUptime + 16
    while ProcessInfo.processInfo.systemUptime < until {
        let answer = try request("check", ["token": token])
        if answer["status"] as? String == "opened" { return }
        if answer["status"] as? String != "pending" { break }
        Thread.sleep(forTimeInterval: 0.2)
    }
    throw CocoaError(.executableNotLoadable)
}

private func verifiedCode(_ url: URL) -> SecStaticCode? {
    var code: SecStaticCode?
    guard SecStaticCodeCreateWithPath(url as CFURL, [], &code) == errSecSuccess else { return nil }
    return code
}

private final class Card: NSPanel {
    override var canBecomeKey: Bool { true }
    override func cancelOperation(_ sender: Any?) { accessory.dismiss() }
}

private final class Canvas: NSView { override var isFlipped: Bool { true } }

// The bundle compiles the same theme tokens and local SVGs into MenuAssets.swift.
struct Palette {
    let dark: Bool
    func color(_ light: Int, _ night: Int) -> NSColor {
        let rgb = dark ? night : light
        return NSColor(srgbRed: CGFloat(rgb >> 16) / 255, green: CGFloat((rgb >> 8) & 255) / 255,
                       blue: CGFloat(rgb & 255) / 255, alpha: 1)
    }
    func mark(agent: String?, job: Bool, kind: String) -> NSImage? {
        if job { return NSImage(systemSymbolName: "square", accessibilityDescription: kind) }
        guard let data = svg(agent ?? "shell"), let image = NSImage(data: data) else { return nil }
        image.size = NSSize(width: iconSize, height: iconSize)
        image.accessibilityDescription = kind
        return image
    }
}

private func workLabels(_ rows: [Object]) -> [String] {
    let prefixes = rows.map { ($0["id"] as? String ?? "").prefix(8) }
    return rows.enumerated().map { index, row in
        let agent = (row["kind"] as? Object)?["agent"] as? String
        let job = row["kind"] as? String == "job"
        let kind = agent.map { $0 == "open_code" ? "OpenCode" : $0.capitalized } ?? (job ? tr("Job", "Задание") : tr("Shell", "Терминал"))
        let name = row["name"] as? String ?? ""
        let generic = name.isEmpty || name.lowercased() == (agent ?? (job ? "job" : "shell")).replacingOccurrences(of: "_", with: "")
        let title = generic ? kind : "\(kind) · \(name)"
        let short = prefixes[index]
        let suffix = prefixes.firstIndex(of: short) == prefixes.lastIndex(of: short) ? "" : " #\(index + 1)"
        return "\(title) · \(short)\(suffix)"
    }
}

private struct FocusReturn {
    let helperActive: () -> Bool
    let previousTerminated: () -> Bool
    let activate: () -> Void

    static func capture() -> FocusReturn? {
        guard let previous = NSWorkspace.shared.frontmostApplication,
              previous != NSRunningApplication.current else { return nil }
        return FocusReturn(
            helperActive: { NSApp.isActive && NSWorkspace.shared.frontmostApplication == NSRunningApplication.current },
            previousTerminated: { previous.isTerminated },
            activate: {
                if #available(macOS 14, *) {
                    NSApp.yieldActivation(to: previous)
                    previous.activate(from: .current, options: [])
                } else {
                    previous.activate(options: [])
                }
            }
        )
    }
}

private final class Accessory: NSObject {
    private var focusReturn: FocusReturn?
    private var item: NSStatusItem!
    private var card: Card?
    private var revision: NSNumber?
    private var busy = false
    private var submitted = false
    private var appearance: String?
    private var query = 0

    func start() {
        item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        let image = NSImage(systemSymbolName: "display", accessibilityDescription: "Guild Server")
        image?.isTemplate = true
        item.button?.image = image
        item.button?.toolTip = "Guild Server · \(boot.prefix(8))"
        item.button?.target = self
        item.button?.action = #selector(presentMenu)
        item.button?.sendAction(on: [.leftMouseDown, .rightMouseDown])
    }

    func finish() {
        card?.orderOut(nil)
        NSStatusBar.system.removeStatusItem(item)
        NSApp.terminate(nil)
    }

    private var presenting = false

    @objc private func presentMenu() {
        guard !presenting, let button = item.button else { return }
        presenting = true
        prepareMenu { menu in
            button.highlight(true)
            menu.popUp(positioning: nil, at: NSPoint(x: 0, y: button.isFlipped ? button.bounds.height : 0), in: button)
            button.highlight(false)
            self.presenting = false
        }
    }

    private struct Preferences: Decodable {
        let language: String?
        let theme_mode: String?

        static func read() -> Preferences? {
            let fd = Darwin.open(state.appendingPathComponent("settings.json").path,
                                 O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
            guard fd >= 0 else { return nil }
            let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
            var info = stat()
            guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
                  info.st_size > 0, info.st_size <= 1024 * 1024,
                  let data = try? file.read(upToCount: Int(info.st_size)) else { return nil }
            return try? JSONDecoder().decode(Preferences.self, from: data)
        }
    }

    func prepareMenu(_ ready: @escaping (NSMenu) -> Void) {
        // Never present the previous language or queue behind a pending Open request.
        DispatchQueue.global(qos: .userInitiated).async {
            let preferences = Preferences.read()
            DispatchQueue.main.async {
                if let preferences {
                    russian = preferences.language == "russian"
                    self.appearance = preferences.theme_mode
                }
                ready(self.makeMenu())
            }
        }
    }

    private func makeMenu() -> NSMenu {
        let menu = NSMenu()
        menu.autoenablesItems = false
        menu.addItem(withTitle: tr("Guild Server · Running", "Сервер Guild · Работает"), action: nil, keyEquivalent: "").isEnabled = false
        menu.addItem(.separator())
        for (text, action) in [(tr("Open Guild", "Открыть Guild"), #selector(openWindow)),
                               (tr("Stop server…", "Остановить сервер…"), #selector(checkWork))] {
            let entry = menu.addItem(withTitle: text, action: action, keyEquivalent: "")
            entry.target = self
            entry.isEnabled = !busy && !submitted
        }
        return menu
    }

    @objc private func openWindow() {
        guard !busy && !submitted else { return }
        discardCard()
        busy = true
        control.async {
            let success = (try? openGuild()) != nil
            DispatchQueue.main.async {
                self.busy = false
                if !success { self.show("openFailed") }
            }
        }
    }

    @objc func dismiss() {
        guard !submitted else { return }
        let target = focusReturn
        discardCard()
        if let target, target.helperActive(), !target.previousTerminated() {
            target.activate()
        }
    }

    private func discardCard() {
        focusReturn = nil
        query += 1
        card?.orderOut(nil)
        card = nil
        revision = nil
    }

    @objc private func checkWork() {
        guard !busy && !submitted else { return }
        query += 1
        revision = nil
        show("checking")
        ask("work", [:])
    }

    @objc private func confirm() {
        guard !busy, !submitted, let revision else { return }
        submitted = true
        show("stopping")
        ask("stop", ["revision": revision])
    }

    private func ask(_ operation: String, _ params: Object) {
        busy = true
        let id = query
        control.async {
            let result = try? request(operation, params)
            DispatchQueue.main.async {
                self.busy = false
                guard self.query == id else { return }
                let status = result?["status"] as? String ?? (self.submitted ? "unknown" : "unavailable")
                if status == "stopping" { return }
                self.submitted = false
                if (status == "work" || status == "changed"), let revision = result?["revision"] as? NSNumber,
                   let rows = result?["rows"] as? [Object], rows.count <= 66 {
                    self.revision = revision
                    self.show(status, rows)
                } else { self.show(status == "unknown" ? status : "unavailable") }
            }
        }
    }

    private func show(_ phase: String, _ rows: [Object] = []) {
        let title: String, message: String
        let question = tr("Stop the session server?", "Остановить сервер сессий?")
        switch phase {
        case "checking":
            title = question
            message = tr("Checking which sessions and jobs would end…", "Проверяем, какие сессии и задания завершатся…")
        case "work":
            title = question
            message = (rows.isEmpty ? tr("No sessions or jobs are running.", "Нет запущенных сессий и заданий.") : tr("These sessions and jobs will end.", "Эти сессии и задания завершатся.")) + tr(" Screens kept only on this server will be lost.", " Экраны, сохранённые только на этом сервере, будут потеряны.")
        case "changed":
            title = tr("Review changes before stopping", "Проверьте изменения перед остановкой")
            message = tr("Work changed. Nothing was stopped. Review the updated list before stopping the server. Unsaved terminal screens will be lost.", "Список изменился. Ничего не остановлено. Проверьте новый список перед остановкой сервера. Несохранённые экраны терминалов будут потеряны.")
        case "stopping":
            title = tr("Stopping the session server…", "Останавливаем сервер сессий…")
            message = tr("Waiting for sessions and jobs to finish closing.", "Ждём завершения сессий и заданий.")
        case "openFailed":
            title = tr("Can’t open Guild", "Не удалось открыть Guild")
            message = tr("This server is unavailable or the window is busy. No new server was started.", "Этот сервер недоступен или окно занято. Новый сервер не запускался.")
        case "unknown":
            title = tr("Can’t confirm shutdown", "Остановка не подтверждена")
            message = tr("The server didn’t confirm the request. Check the menu bar before trying again.", "Сервер не подтвердил запрос. Проверьте строку меню перед повторной попыткой.")
        default:
            title = tr("Can’t verify running work", "Не удалось проверить список")
            message = tr("Guild couldn’t load the full list. Nothing was stopped. Try again from the menu bar.", "Не удалось загрузить полный список. Ничего не остановлено. Повторите попытку из строки меню.")
        }
        let panel = card ?? Card(contentRect: .zero, styleMask: [.borderless], backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false
        panel.isFloatingPanel = true
        panel.isMovableByWindowBackground = true
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.title = title
        let systemDark = NSApp.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        let p = Palette(dark: appearance == "dark" || (appearance != "light" && systemDark))
        let width = p.width - p.inset * 2
        let body = Canvas()
        func surface(_ view: NSView, _ color: NSColor, _ radius: CGFloat) {
            view.wantsLayer = true
            view.layer?.backgroundColor = color.cgColor
            view.layer?.cornerRadius = radius
            view.layer?.borderWidth = 1
            view.layer?.borderColor = p.primary.withAlphaComponent(0.17).cgColor
        }
        surface(body, p.card, p.cardRadius)
        var y = p.inset
        for (text, heading) in [(title, true), (message, false)] {
            let field = NSTextField(wrappingLabelWithString: text)
            field.font = heading ? .boldSystemFont(ofSize: p.titleSize) : .systemFont(ofSize: p.bodySize)
            field.textColor = heading ? p.primary : p.secondary
            field.preferredMaxLayoutWidth = width
            let height = ceil(field.fittingSize.height / p.lineHeight) * p.lineHeight
            field.frame = NSRect(x: p.inset, y: y, width: width, height: height)
            body.addSubview(field)
            y += height + (heading ? p.titleGap : p.gap)
        }
        if !rows.isEmpty {
            let scroll = NSScrollView()
            scroll.drawsBackground = false
            scroll.hasVerticalScroller = true
            scroll.autohidesScrollers = true
            scroll.scrollerStyle = .overlay
            let full = CGFloat(rows.count) * (p.row + p.gap) - p.gap
            let height = min(full, max(p.row, (NSScreen.main?.visibleFrame.height ?? 640) - y - 140))
            scroll.frame = NSRect(x: p.inset, y: y, width: width, height: height)
            let list = Canvas(frame: NSRect(x: 0, y: 0, width: width, height: full))
            let titles = workLabels(rows)
            for (index, row) in rows.enumerated() {
                let line = NSView(frame: NSRect(x: 0, y: CGFloat(index) * (p.row + p.gap), width: width, height: p.row))
                surface(line, p.raised, p.rowRadius)
                let agent = (row["kind"] as? Object)?["agent"] as? String
                let job = row["kind"] as? String == "job"
                let text = titles[index]
                let icon = NSImageView(frame: NSRect(x: 9, y: (p.row - p.iconSize) / 2, width: p.iconSize, height: p.iconSize))
                icon.image = p.mark(agent: agent, job: job, kind: text)
                if job { icon.contentTintColor = p.secondary }
                line.addSubview(icon)
                let value = row["state"] as? String ?? "unverified"
                let labels = ["working":"Работает", "running":"Запущено", "idle":"Простой", "starting":"Запуск", "waiting":"Ожидает", "closing":"Завершение", "failed":"Ошибка", "unverified":"Не проверено"]
                let status = NSTextField(labelWithString: tr(value.capitalized, labels[value] ?? "Неизвестно"))
                status.textColor = p.secondary
                status.sizeToFit()
                status.setFrameOrigin(NSPoint(x: width - status.frame.width - 10, y: (p.row - status.frame.height) / 2))
                let label = NSTextField(labelWithString: text)
                label.lineBreakMode = .byTruncatingMiddle
                label.textColor = p.primary
                label.frame = NSRect(x: 32, y: (p.row - p.lineHeight) / 2, width: status.frame.minX - 40, height: p.lineHeight)
                label.toolTip = text
                line.addSubview(label)
                line.addSubview(status)
                list.addSubview(line)
            }
            scroll.documentView = list
            body.addSubview(scroll)
            y += height + p.gap
        }
        var right = p.width - p.inset
        func button(_ text: String, _ danger: Bool, _ action: Selector) -> NSButton {
            let button = NSButton(title: text, target: self, action: action)
            button.isBordered = false
            button.attributedTitle = NSAttributedString(string: text, attributes: [.foregroundColor: danger ? p.contrast : p.primary, .font: NSFont.systemFont(ofSize: p.bodySize)])
            let w = ceil(button.attributedTitle.size().width) + 34
            right -= w
            button.frame = NSRect(x: right, y: y, width: w, height: p.button)
            surface(button, danger ? p.danger : p.card, p.button/2)
            button.layer?.borderColor = (danger ? p.danger : p.accent).cgColor
            body.addSubview(button)
            right -= 8
            return button
        }
        let deciding = ["work", "changed", "checking"].contains(phase)
        if deciding || submitted {
            let stop = button(submitted ? tr("Stopping…", "Остановка…") : tr("Stop server", "Остановить сервер"), true, #selector(confirm))
            stop.isEnabled = !submitted && phase != "checking"
            if !stop.isEnabled { stop.alphaValue = 0.45 }
        }
        let cancel = submitted ? nil : button(deciding ? tr("Cancel", "Отмена") : tr("Close", "Закрыть"), false, #selector(dismiss))
        cancel?.keyEquivalent = "\u{1b}"
        body.frame = NSRect(x: 0, y: 0, width: p.width, height: y + p.button + p.inset)
        panel.setContentSize(body.frame.size)
        panel.contentView = body
        panel.defaultButtonCell = nil
        panel.initialFirstResponder = cancel
        panel.center()
        presentCard(phase, reusing: card != nil) {
            NSApp.activate(ignoringOtherApps: true)
            panel.makeKeyAndOrderFront(nil)
        }
        panel.makeFirstResponder(cancel)
        card = panel
    }

    private func presentCard(_ phase: String, reusing: Bool,
                             capture: () -> FocusReturn? = FocusReturn.capture, reveal: () -> Void) {
        // AppKit can hide a retained panel. Only a new Stop gesture starts checking again.
        guard !reusing || phase == "checking" else { return }
        focusReturn = capture()
        reveal()
    }
}

private let accessory = Accessory()
#if MENU_CONTROL_TEST
control.sync {
    do {
        if args[2] == "activate" {
            try openGuild()
        } else {
            // Inspect the launch ticket without ever starting a window.
            let open = try request("open")
            guard open["status"] as? String == "launch", let token = open["token"] as? String,
                  try request("check", ["token": token])["status"] as? String == "pending" else { exit(2) }
        }
        let work = try request("work")
        guard work["status"] as? String == "work", let revision = work["revision"] as? NSNumber,
              let rows = work["rows"] as? [Object], rows.isEmpty,
              try request("stop", ["revision": revision])["status"] as? String == "stopping" else { exit(2) }
        FileHandle.standardError.write(Data("menu control complete\n".utf8))
        exit(0)
    } catch {
        exit(3)
    }
}
#elseif MENU_PREVIEW
private extension Accessory {
    func checkReopening() -> Bool {
        var reveals = 0
        var returns: [String] = []
        func present(_ phase: String, from app: String, reusing: Bool = true) {
            presentCard(phase, reusing: reusing, capture: {
                FocusReturn(helperActive: { true }, previousTerminated: { false },
                            activate: { returns.append(app) })
            }, reveal: { reveals += 1 })
        }
        present("checking", from: "Desktop", reusing: false)
        present("work", from: "Other")
        guard reveals == 1 else { return false }
        present("checking", from: "Other")
        print("panel reveals after second Stop=\(reveals)")
        guard reveals == 2 && returns.isEmpty else { return false }
        present("work", from: "Desktop")
        present("changed", from: "Desktop")
        dismiss()
        return reveals == 2 && returns == ["Other"]
    }

    func checkDismissal() -> Bool {
        var activations = 0
        var active = true
        var terminated = false
        let target = FocusReturn(helperActive: { active }, previousTerminated: { terminated },
                                 activate: { activations += 1 })
        focusReturn = target
        dismiss()
        dismiss()
        print("focus returns after cancel=\(activations)")
        guard activations == 1 else { return false }

        focusReturn = target
        active = false
        dismiss()
        active = true
        dismiss()
        focusReturn = target
        terminated = true
        dismiss()
        terminated = false
        focusReturn = target
        discardCard()
        dismiss()
        focusReturn = target
        submitted = true
        dismiss()
        submitted = false
        discardCard()
        print("additional focus returns=\(activations - 1)")
        return activations == 1
    }
}

private func checkPresentation() throws -> Bool {
    try FileManager.default.createDirectory(at: state, withIntermediateDirectories: false)
    defer { try? FileManager.default.removeItem(at: state) }
    let labels = workLabels(["12345678-a", "12345678-b", "abcdef01-c"].map {
        ["id": $0, "kind": ["agent": "open_code"], "name": "same"]
    })
    var valid = Set(labels).count == 3 && labels.allSatisfy { $0.hasPrefix("OpenCode · same · ") }
    print("distinct labels=\(Set(labels).count)")
    for dark in [false, true] {
        let palette = Palette(dark: dark)
        let marks = ["claude", "codex", "open_code", "pi"].compactMap {
            palette.mark(agent: $0, job: false, kind: $0)?.tiffRepresentation
        }
        print("dark=\(dark) distinct marks=\(Set(marks).count)")
        if Set(marks).count != 4 { valid = false }
    }
    for (language, title) in [("english", "Open Guild"), ("russian", "Открыть Guild"), ("english", "Open Guild")] {
        let data = try JSONSerialization.data(withJSONObject: ["language": language])
        try data.write(to: state.appendingPathComponent("settings.json"), options: .atomic)
        var observed: String?
        accessory.prepareMenu { observed = $0.item(at: 2)?.title }
        let until = Date().addingTimeInterval(2)
        while observed == nil && Date() < until { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        print("\(language): \(observed ?? "missing")")
        if observed != title { valid = false }
    }
    return accessory.checkDismissal() && accessory.checkReopening() && valid
}
exit(try checkPresentation() ? 0 : 1)
#else
private let app = NSApplication.shared
app.setActivationPolicy(.accessory)
accessory.start()
owner.setEventHandler { accessory.finish() }
owner.resume()
// The serial queue reads replies synchronously. Outside a request, EOF means
// that the owner has finished its drain and is waiting for this child.
disconnect.setEventHandler {
    var byte: UInt8 = 0
    if recv(0, &byte, 1, MSG_PEEK | MSG_DONTWAIT) == 0 {
        disconnect.cancel()
        DispatchQueue.main.async { accessory.finish() }
    }
}
disconnect.resume()
if getppid() != parent { exit(0) }
app.run()
#endif
