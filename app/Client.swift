import AppKit
import Foundation
import SwiftUI

struct Volume: Decodable, Identifiable, Equatable {
    var bsd, label, model, `protocol`, state, reason, message: String
    var readonly, dirty: Bool
    var mount: String?
    var total: Int64
    var free: Int64?
    var id: String { bsd }
    var name: String { label.isEmpty ? "NTFS Disk" : label }
    var mounted: Bool { state == "mounted" || state == "native" }
    var writable: Bool { state == "mounted" && !readonly }
}
struct Disk: Decodable, Identifiable, Hashable {
    var bsd, model, `protocol`: String
    var size: Int64
    var id: String { bsd }
    @MainActor var title: String { "\(model.isEmpty ? L10n.shared("externalDisk") : model) · \(L10n.shared.size(size)) · \(bsd)" }
}
struct Status: Decodable {
    var version: String
    var auto, needFDA: Bool
    var erasing: String?
    var volumes: [Volume]
    var disks: [Disk]
}
struct Failure: LocalizedError { var errorDescription: String? }

/// Servisle konuşur: bağlantı başına bir satır JSON istek, bir satır yanıt.
enum Service {
    static let socket = "/var/run/cilingir.sock"

    static func call(_ q: [String: Any]) async throws -> Data {
        let body = try JSONSerialization.data(withJSONObject: q) + Data("\n".utf8)
        return try await withCheckedThrowingContinuation { c in
            DispatchQueue.global(qos: .userInitiated).async { c.resume(with: Result { try exchange(body) }) }
        }
    }
    private static func exchange(_ body: Data) throws -> Data {
        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        defer { close(fd) }
        var on: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, 4)
        var a = sockaddr_un()
        a.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &a.sun_path) { $0.copyBytes(from: socket.utf8) }
        let ok = withUnsafePointer(to: &a) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) } }
        guard ok == 0 else { throw Failure(errorDescription: "errService") }
        guard body.withUnsafeBytes({ write(fd, $0.baseAddress, $0.count) }) == body.count else { throw Failure(errorDescription: "errService") }
        var out = Data(), buf = [UInt8](repeating: 0, count: 65536)
        while out.last != 10 {
            let n = read(fd, &buf, buf.count)
            if n <= 0 { throw Failure(errorDescription: "errService") }
            out.append(buf, count: n)
        }
        return out
    }
}

@MainActor final class Model: ObservableObject {
    @Published var status: Status?
    @Published var busy: Set<String> = []
    @Published var error: String?
    private var timer: Timer?

    init() {
        timer = .scheduledTimer(withTimeInterval: 1.5, repeats: true) { [weak self] _ in Task { @MainActor in await self?.refresh() } }
        Task { await refresh() }
    }
    var volumes: [Volume] { status?.volumes ?? [] }
    var icon: String {
        guard let s = status else { return "externaldrive.badge.questionmark" }
        if s.needFDA || s.volumes.contains(where: { $0.state == "error" || ($0.mounted && $0.readonly) }) { return "externaldrive.badge.exclamationmark" }
        return s.volumes.contains(where: \.writable) ? "externaldrive.fill.badge.checkmark" : "externaldrive"
    }
    func refresh() async {
        status = try? JSONDecoder().decode(Status.self, from: await Service.call(["cmd": "status"]))
        warn()
    }
    /// Yazılamayan diski, panel hiç açılmasa da bir kez söyler. Disk çıkarılınca unutulur.
    private var warned: Set<String> = []
    private func warn() {
        let bad = volumes.filter { $0.state == "mounted" && ["unclean", "hibernated"].contains($0.reason) }
        warned.formIntersection(bad.map(\.bsd))
        guard let v = bad.first(where: { !warned.contains($0.bsd) }) else { return }
        warned.insert(v.bsd)
        // Pencere açıkken durum yenilemesi beklemesin diye ayrı bir turda gösterilir.
        DispatchQueue.main.async { Self.alert(v) }
    }
    private static func alert(_ v: Volume) {
        let t = L10n.shared, a = NSAlert()
        a.alertStyle = .warning
        a.icon = NSImage(named: "AppIcon")
        a.messageText = "\(v.name): \(t("problemTitle"))"
        a.informativeText = v.reason == "hibernated" ? t("noteHibernated") : [t("problemWhy"), t("problemBody"), t("problemRepair")].joined(separator: "\n\n")
        a.addButton(withTitle: t("close"))
        a.addButton(withTitle: t("open"))
        a.window.level = .floating
        NSApp.activate(ignoringOtherApps: true)
        if a.runModal() == .alertSecondButtonReturn, let m = v.mount { NSWorkspace.shared.open(URL(fileURLWithPath: m)) }
    }
    func send(_ cmd: String, _ bsd: String, _ extra: [String: Any] = [:], then: @escaping () -> Void = {}) {
        busy.insert(bsd); error = nil
        Task {
            do {
                let d = try await Service.call(extra.merging(["cmd": cmd, "bsd": bsd]) { a, _ in a })
                let r = try JSONSerialization.jsonObject(with: d) as? [String: Any]
                if r?["ok"] as? Bool == true { then() } else {
                    // İzin eksikse üstteki kart zaten söylüyor ve izin gelince kendiliğinden kalkıyor.
                    let e = r?["error"] as? String ?? "?"
                    error = e == "fdaTitle" ? nil : e
                }
            } catch { self.error = error.localizedDescription }
            busy.remove(bsd)
            await refresh()
        }
    }
}

let appName = Bundle.main.object(forInfoDictionaryKey: "CFBundleName") as? String ?? "NTFS"

/// Root servisinin kurulumu; macOS'in yönetici parolası penceresini kullanır.
enum Installer {
    static let helper = "/Library/Application Support/Cilingir/Cilingir Service.app"
    static var serviceName: String { ((helper as NSString).lastPathComponent as NSString).deletingPathExtension }
    static var bundled: String { Bundle.main.resourcePath! + "/install.sh" }
    /// Kurulu servis bu uygulamadakiyle aynı mı?
    static var current: Bool {
        let b = "/Contents/MacOS/cilingir"
        return FileManager.default.contentsEqual(atPath: helper + b, andPath: Bundle.main.resourcePath! + "/Cilingir Service.app" + b)
    }
    @MainActor static func run(_ verb: String) async -> String? {
        let cmd = "/bin/bash '\(bundled.replacingOccurrences(of: "'", with: "'\\''"))' \(verb)"
        let prompt = L10n.shared("installPrompt", ["app": appName]).replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"")
        let src = "do shell script \"\(cmd.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\""))\" with administrator privileges with prompt \"\(prompt)\""
        return await withCheckedContinuation { c in
            DispatchQueue.global().async {
                let p = Process(), e = Pipe()
                p.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
                p.arguments = ["-e", src]
                p.standardError = e; p.standardOutput = FileHandle.nullDevice
                do { try p.run() } catch { c.resume(returning: error.localizedDescription); return }
                let t = String(decoding: e.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
                p.waitUntilExit()
                c.resume(returning: p.terminationStatus == 0 ? nil : t.contains("-128") ? "errCancelled" : t)
            }
        }
    }
    static func openFDA() {
        NSWorkspace.shared.open(URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")!)
        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: helper)])
    }
}
